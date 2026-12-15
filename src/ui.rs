//! The control window UI: transport, cue list, inspector, active cues and outputs.

pub(crate) mod align_place;
pub(crate) mod align_ui;
mod audio_buses;
mod audition;
pub use audition::pictures_wanted as audition_pictures_wanted;
mod canvas_layout;
mod inspector;
mod keys;
mod leave;
mod mask_ui;
pub use leave::Question;
#[cfg(target_os = "macos")]
pub(crate) use leave::quit_would_ask;
mod menus;
pub(crate) mod mpcdi_ui;
use menus::menu_bar;
mod modern;
mod overrides;
mod preview;
mod preview_edit;
mod room_audio;
pub(crate) use preview::part_shape;
mod net_media;
mod network;
mod newer_file;
pub(crate) use network::{login_note, own_addresses, path_to, peer_address};
pub(crate) use newer_file::opened as note_opened;
mod settings;
// The 3D stage (0.25.0): its view in a preview and its settings page.
pub(crate) mod stage_edit;
// Line-up on the 3D stage's page (mapping plan 4.4): the draft.
pub(crate) mod stage_lineup;
pub(crate) mod stage_projectors;
pub(crate) mod stage_view;
// The screen cue's page in the inspector (mapping plan 4.2).
mod screen_cue;
pub(crate) mod shader_cue;
mod text_cue;
mod wave_edit;
// Image sequences: the question, the Add item's answer, the cue's rows.
mod cue_media;
mod sequence_ui;
pub(crate) mod theme;
mod timeline;
pub(crate) mod variants_ui;
#[cfg(test)]
mod variants_ui_tests;

use crate::clicker::{BACK_GUARD, Button, Do};
use crate::clock::{self, TimeOfDay};
use crate::dock::{self, Pane};
use crate::engine::{ActiveCue, CueStatus, DeckStep, Engine};
use crate::gpu::{Geometry, Homography, Slot};
use crate::history::History;
use crate::media::convert::HapKind;
use crate::media::waveform::WaveState;
use crate::media::{ProbeState, audio, camera};
use crate::mesh::Mesh;
use crate::recovery;
use crate::relink;
use crate::remote::{Command, RemoteStatus};
use crate::render::{OutputGroup, OutputLayer, OutputPreview};
use crate::show::props::Part;
use crate::show::*;
use egui::{Align, Color32, CornerRadius, Key, Layout, RichText, Sense, Stroke, Ui, Vec2, pos2};
pub use settings::SettingsPage;
pub(crate) use settings::{
    DECODING, PROGRAMS, RECOVERY_AND_LOGS, STREAMING_SERVER, TEST_MODE_ITEM, path as settings_path,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

pub struct MonitorInfo {
    /// What shows keep to find the display again (the system's name for it).
    pub name: String,
    /// What the display is, if the system says ("Built-in Retina Display").
    pub model: Option<String>,
    /// What stays the same for this monitor, if the system says.
    pub hardware: Option<String>,
    pub size: (u32, u32),
    pub refresh_hz: Option<f32>,
    pub primary: bool,
    /// Windows drives it through its basic display driver: no graphics
    /// driver for its card (`adapters::is_basic_display_driver`).
    pub basic_driver: bool,
}

impl MonitorInfo {
    /// What to call the display on screen: what it is, else the system's name.
    pub fn title(&self) -> &str {
        self.model.as_deref().unwrap_or(&self.name)
    }
}

/// Where an enabled output is currently being shown.
pub enum OutputRoute {
    MainWindow,
    /// Fullscreen on the named display.
    Display(String),
    /// On a sub display, part of the named display.
    SubDisplay {
        name: String,
        display: String,
    },
}

/// An output's current layer stack, previewed live in the main window.
pub struct PreviewOutput {
    pub id: OutputId,
    pub name: String,
    pub layers: Vec<OutputLayer>,
    /// The output's corner pin.
    pub warp: Homography,
    /// Its mesh warp, in place of the corner pin.
    pub mesh: Option<std::sync::Arc<crate::mesh::Mesh>>,
    /// The part of a shared picture it shows, as the mesh sees it.
    pub slice: [f32; 4],
    /// Pixel size of the output's canvas (its display or sub display): the
    /// preview's shape. For a display showing part of another's picture, the
    /// part's size.
    pub canvas: (u32, u32),
    /// Pixel size of the picture its layers are laid out on: `canvas`, or for a
    /// part, the other display's whole picture (the warp then takes the part).
    pub picture: (u32, u32),
}

/// A playing cue's bar, moved by hand: where it was moved to, kept on
/// screen until the cue has caught up with it.
#[derive(Clone, Copy)]
struct Scrub {
    pos: f64,
    /// Being dragged, or moved by the wheel a moment ago.
    moving: bool,
    /// Where it was asked to jump to last, and when.
    sent_pos: f64,
    sent: f64,
    /// When it was last moved (or let go).
    released: f64,
}

/// A drag with Shift held, which moves every cue that can be scrubbed by the
/// same amount: where each one was when the drag began.
struct GroupDrag {
    anchor: u64,
    from: f64,
    starts: HashMap<u64, f64>,
}

/// How often a seek is asked for while a bar is moved (seconds).
const SCRUB_EVERY: f64 = 0.2;
/// How long a bar stays where it was let go, waiting for the picture to arrive.
const SCRUB_HOLD: f64 = 1.0;
/// Seconds moved per point of mouse wheel or trackpad scroll over a bar.
const SCRUB_PER_POINT: f64 = 0.05;
/// How long after the last wheel movement the jump is made for good.
const SCRUB_WHEEL_REST: f64 = 0.25;

/// What a file dialog that is open is for, and so what its answer does.
#[derive(Clone, Debug, PartialEq)]
pub enum DialogFor {
    OpenShow,
    SaveShow,
    /// A file for a new cue of this type.
    AddCue(CueType),
    /// A different file for this cue.
    BrowseFile(CueId, CueType),
    /// Where this cue's missing file is now.
    LocateFile(CueId, CueType),
    /// Where the 3D stage's missing venue model is now.
    LocateVenue,
    /// Where the model file screens are made of, missing from here, is now.
    LocateScreenModel(PathBuf),
    ExportCueSheet,
    /// A folder to search for missing files.
    RelinkFolder,
    /// A folder to copy the show's media into.
    CollectMedia,
    /// A folder for the media manager's library.
    LibraryFolder,
    /// A model of the venue for the 3D stage.
    Venue,
    /// A model file to make a screen of (*+ Add a screen ▸ From a model file…*).
    ScreenModel,
    /// Where to write a sample venue as a .glb.
    SampleGlb(crate::stage3d::samples::SampleVenue),
    /// The folder this display's recording is written into.
    RecordFolder(OutputId),
    /// An MPCDI file for this display (*Use an MPCDI file…*).
    MpcdiFile(OutputId),
    /// Where the displays' MPCDI file, missing from here, is now.
    LocateMpcdi(PathBuf),
    /// A mask picture for this cue (or template): *Blend and mask ▸ Mask
    /// picture ▸ Choose…*.
    MaskFile(CueId),
    /// Where the cues' mask file, missing from here, is now.
    LocateMask(PathBuf),
    /// A cue's file for one choice of the variant set it follows (`show::variants`).
    VariantFile(CueId, u32, CueType),
    /// Where the cues' alternative file, missing from here, is now.
    LocateVariant(PathBuf, CueType),
    /// One picture of an image sequence, for a new cue of the whole
    /// sequence (*Cue ▸ Add ▸ Image sequence…*).
    AddSequence,
    /// A folder holding an image sequence, for a new cue of it.
    AddSequenceFolder,
}

impl DialogFor {
    /// What the answer `path` asks for. `changed` is whether the show was
    /// edited while the dialog was open.
    fn answer(self, path: PathBuf, changed: bool) -> Action {
        match self {
            DialogFor::OpenShow => Action::OpenShowFile(path, changed),
            DialogFor::SaveShow => Action::SaveShowTo(path),
            DialogFor::AddCue(ty) => Action::AddCueFile(ty, path),
            DialogFor::BrowseFile(id, _) => Action::SetCueFile(id, path),
            DialogFor::LocateFile(id, _) => Action::RelinkCue(id, path),
            DialogFor::LocateVenue => Action::RelinkVenue(path),
            DialogFor::LocateScreenModel(old) => Action::RelinkScreenModel(old, path),
            DialogFor::ExportCueSheet => Action::ExportCueSheet(path),
            DialogFor::RelinkFolder => Action::RelinkFolder(path),
            DialogFor::CollectMedia => Action::CollectMedia(path),
            DialogFor::LibraryFolder => Action::AddLibraryFolder(path),
            DialogFor::Venue => Action::Stage(stage_edit::StageEdit::SetVenue(path)),
            DialogFor::ScreenModel => Action::Stage(stage_edit::StageEdit::ModelFile(path)),
            DialogFor::SampleGlb(kind) => {
                Action::Stage(stage_edit::StageEdit::ExportGlb(kind, path))
            }
            DialogFor::RecordFolder(id) => Action::SetRecordFolder(id, path),
            DialogFor::MpcdiFile(id) => Action::UseMpcdi(id, path),
            DialogFor::LocateMpcdi(old) => Action::RelinkMpcdi(old, path),
            DialogFor::MaskFile(id) => Action::SetMaskFile(id, path),
            DialogFor::LocateMask(old) => Action::RelinkMask(old, path),
            DialogFor::VariantFile(id, choice, _) => Action::SetVariantFile(id, choice, path),
            DialogFor::LocateVariant(old, _) => Action::RelinkVariant(old, path),
            DialogFor::AddSequence | DialogFor::AddSequenceFolder => Action::AddSequenceFrom(path),
        }
    }
}

/// A save being written on a thread of its own: serialising the show and
/// flushing it to the disk can take tens of milliseconds, a dropped frame on
/// every output if it happens on the main thread.
struct SaveJob {
    path: PathBuf,
    done: std::sync::mpsc::Receiver<Result<(), String>>,
    /// The show as it was saved, which is what it is "unchanged" against.
    snapshot: Option<String>,
}

/// A save asked for while another was still being written (a slow disk, a
/// Save As to a new name a moment after a Save): the show as it was then, and
/// where it goes. Started as soon as the save before it has finished.
struct NextSave {
    path: PathBuf,
    copy: Show,
    snapshot: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlideField {
    Fade,
    Duration,
}

/// A file or folder dialog that is open on a thread of its own, so the show
/// keeps running behind it: a dialog on the event loop's thread would freeze
/// every fade, wait and picture until it was closed.
struct OpenDialog {
    purpose: DialogFor,
    answer: std::sync::mpsc::Receiver<Option<PathBuf>>,
    /// The show as it was when the dialog opened.
    shown: String,
}

/// The dialog that picks the images of a slide show (several at once, so it
/// has its own answer: a list), for a new slide show or for `group`.
struct SlideDialog {
    group: Option<CueId>,
    answer: std::sync::mpsc::Receiver<Vec<PathBuf>>,
}

/// The dialog that picks a presentation to take slides from.
struct DeckDialog {
    group: Option<CueId>,
    /// Where a new slide show goes: after this cue, in this list, as it was
    /// when the file was asked for (the import can take minutes).
    anchor: Option<CueId>,
    list: u32,
    answer: std::sync::mpsc::Receiver<Option<PathBuf>>,
}

/// What a presentation gave: the pictures with their timing (see
/// `slides_export::match_timings`).
struct Imported {
    name: String,
    slides: Vec<(PathBuf, Option<f64>, Option<f64>)>,
    /// A deck with no advance times in it is a speaker's: stepped with GO.
    advance: Advance,
    how: String,
    /// Said to the operator after: the timings weren't used, or the like.
    note: Option<String>,
}

/// A presentation being turned into pictures by the office program, on a thread.
struct DeckImport {
    group: Option<CueId>,
    anchor: Option<CueId>,
    list: u32,
    name: String,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    answer: std::sync::mpsc::Receiver<Result<Imported, String>>,
    started: std::time::Instant,
}

/// Copying a show's media into a folder, on its own thread.
struct CollectJob {
    done: std::sync::mpsc::Receiver<relink::Collected>,
    progress: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    total: usize,
    dest: PathBuf,
}

/// How the streaming server that NewQ runs itself is doing (set by the app).
pub use crate::mediamtx::Status as HostingStatus;

#[derive(Default)]
pub struct UiState {
    /// The inspector's tabs, copied properties and templates page (`inspector`).
    pub inspector: inspector::State,
    /// The window being drawn: None the main window, else a pane's pop-out
    /// (so a dialog asked for in one opens there).
    pub drawing_in: Option<Pane>,
    /// Shader files as last read and checked on a thread (`shader_cue`).
    pub shader_looks: shader_cue::Looks,
    /// The show network as its thread last published it (set by the app each pass).
    pub net: std::sync::Arc<crate::net::hub::NetView>,
    /// What the page asked of it, for the app to pass on.
    pub net_requests: Vec<crate::net::hub::NetAction>,
    /// NewQ starts at login on this computer (`autostart`), and a change asked
    /// on the Show network page.
    pub start_at_login: bool,
    pub start_at_login_request: Option<bool>,
    /// When this start removed the entry an older NewQ had made by itself
    /// (`autostart::SWITCHED_OFF`, `network::login_note`).
    pub login_note_since: Option<std::time::Instant>,
    /// A display computer opened as NewQ: its banner's *Open as a display
    /// computer* was pressed (the app switches to display mode).
    pub open_as_display_request: bool,
    /// A follower: the primary is running a test that this computer plays
    /// along with and measures itself for (set by the app each pass).
    pub following_test: bool,
    /// A show a second copy of NewQ was started with (`App::take_handoffs`):
    /// opened on the next frame as File ▸ Open would.
    pub handed_show: Option<PathBuf>,
    /// The media manager as it last published (set by the app each pass).
    pub media: std::sync::Arc<crate::net::media::MediaView>,
    /// Messages the media rows asked to send to a computer (the app passes them on).
    pub media_requests: Vec<(crate::net::node::NodeId, crate::net::proto::Msg)>,
    /// The page's fields being typed in.
    net_edit: network::Editing,
    /// Which arrangement of the new interface is showing.
    pub modern_view: modern::View,
    /// The streaming server NewQ runs for "Run the server in NewQ".
    pub hosting: HostingStatus,
    /// Set by ticking "Run the server in NewQ" (or its Allow button): this
    /// computer is to be allowed to run a server for a show. The app saves it.
    pub hosting_allow_request: std::cell::Cell<bool>,
    pub selected: Option<CueId>,
    /// Every cue picked with Ctrl/Shift-click, `selected` among them. Only
    /// counts while `selected` is still `multi_for`: any other way of choosing
    /// a cue ends the multiple selection.
    multi: Vec<CueId>,
    multi_for: Option<CueId>,
    /// Cues copied with Copy or Cut, for Paste (kept while another show is opened).
    clipboard: Vec<Cue>,
    /// Which show the clipboard was copied from (`show_epoch` then), and whether it was cut.
    clipboard_epoch: u64,
    clipboard_cut: bool,
    /// Counts the shows opened (and test shows): cue numbers mean other cues in another.
    pub show_epoch: u64,
    pub show_path: Option<PathBuf>,
    /// The show's file was saved by a newer NewQ: kept from a plain Save.
    pub newer_file: Option<newer_file::NewerFile>,
    pub monitors: Vec<MonitorInfo>,
    /// Which of them the main window is on (set each frame by the app).
    pub control_monitor: Option<usize>,
    /// Presenter remote: the button to learn the key of (asked by the settings
    /// page, passed on by the app), the one being learned, where the keys are
    /// noticed and when Back last paused (see `clicker`).
    pub clicker_learn_request: Option<crate::clicker::Button>,
    pub clicker_cancel_learning: bool,
    pub clicker_learning: Option<crate::clicker::Button>,
    pub clicker_global: bool,
    pub clicker_status: String,
    pub clicker_paused_at: Option<std::time::Instant>,
    /// GO's guard against a second press (`Show::go_guard_ms`).
    pub go_guard: GoGuard,
    /// Reading LTC (set by the app): what it reads, or why it can't; None
    /// while the show doesn't follow LTC here.
    pub ltc_status: Option<Result<String, String>>,
    /// NewQ is holding the computer awake because outputs are open (set by the app).
    pub keeping_awake: bool,
    /// Outputs are open and the computer is on its battery (set by the app).
    pub on_battery: bool,
    /// The statistics window (Tools menu) is showing, and what it has measured.
    pub stats_open: bool,
    pub live_stats: Vec<crate::stats::Sample>,
    /// Also write what it measures to `newq-stats.csv` in the log folder.
    pub stats_to_file: bool,
    /// How fast each output's display window is drawing (set each frame by the app).
    pub output_fps: HashMap<OutputId, f32>,
    /// What each display's window on this computer shows of the HDR asked
    /// for, where it isn't plain SDR (set each frame by the app,
    /// `render::output_hdr`).
    pub output_hdr: HashMap<OutputId, crate::deep::HdrShown>,
    /// This computer's output windows that are drawing continuously, a
    /// monitor each: how fast, and their late frames (`App::update_outputs`).
    pub drawing: Vec<crate::net::measure::MonitorRate>,
    /// How fast the main window itself is drawing, and when that was read.
    pub preview_fps: Option<(f32, std::time::Instant)>,
    /// Every enabled output, previewed in the main window (set each frame by the app).
    pub previews: Vec<PreviewOutput>,
    pub routes: HashMap<OutputId, OutputRoute>,
    /// The output shown on the timeline workspace's monitor (the first when
    /// unset or gone). Each Preview pane has its own (`dock::PreviewPane::output`).
    pub preview_output: Option<OutputId>,
    /// The multiview's Layout window is open, from the preview host that
    /// opened it (it draws it: there is one layout, the show's).
    pub multiview_editor: Option<u8>,
    /// What each preview host's 3D view keeps between frames.
    pub preview_stage: HashMap<u8, stage_view::StageViewState>,
    /// Arranging pictures on the previews: their zoom, the drag under way
    /// (`ui::preview_edit`).
    pub preview_edit: preview_edit::PreviewEdit,
    /// The Preview panes showing, by instance (noted at the start of each frame
    /// of the main window, since the dock is taken out while it is drawn).
    pub preview_panes_open: Vec<u8>,
    /// Those of them in sight: in a window of their own, or in front of their
    /// tabs in a dock that is drawn (not the new interface's, nor while the
    /// timeline workspace takes the panes' place).
    pub preview_panes_seen: Vec<u8>,
    /// A preview's "+" asked for another (made after the frame).
    pub want_new_preview: bool,
    /// The 3D stage: what the app and the 3D views share (`stage_view`).
    pub stage: stage_view::StageShared,
    /// The displays' MPCDI files: how they stand (set by the app each pass)
    /// and the files being read for *Use an MPCDI file…* (`mpcdi_ui`).
    pub mpcdi: mpcdi_ui::MpcdiShared,
    /// A projector's line-up in progress (`stage_lineup`): UI state, never in
    /// the show until *Done*. The app sends its crosses to the computer that
    /// drives the projector, and `End` once it is gone.
    pub line_up: Option<stage_lineup::LineUpDraft>,
    /// Camera alignment's window (`align_ui`) and what the app tells it
    /// (`app/align.rs`): UI state, never in the show until *Apply*.
    pub align: crate::align::session::AlignUi,
    /// The one governor of every preview (`preview_pace`): the app tells it
    /// how the outputs are doing each pass; each preview asks it
    /// (`preview_budget`) before it draws.
    pub preview_governor: crate::preview_pace::PreviewGovernor,
    /// The bars of playing cues that were moved by hand, by cue instance.
    scrubs: HashMap<u64, Scrub>,
    /// A Shift-drag that moves all the bars together.
    group_drag: Option<GroupDrag>,
    /// Output whose corner pin is being edited on its preview.
    pub geometry_edit: Option<OutputId>,
    /// Sub display whose area is being edited.
    pub area_edit: Option<OutputId>,
    /// What each fullscreen window shows, by monitor index: its size and outputs.
    pub screens: HashMap<usize, ((u32, u32), Vec<OutputGroup>)>,
    /// The monitor each connected sub display is on.
    pub sub_monitors: HashMap<OutputId, usize>,
    /// What each of the show's displays is attached to right now.
    pub display_states: HashMap<OutputId, DisplayState>,
    /// Displays and sub displays whose monitor isn't connected.
    pub dark_outputs: HashSet<OutputId>,
    /// The corner (or whole area) last clicked in an open editor, which the
    /// arrow keys move. Set while drawing, hence the `Cell`.
    handle_sel: Cell<Option<HandleSel>>,
    /// The main window's close button (Alt+F4) or a Mac's app menu asked to
    /// quit: asked about in the next frame (`leave::ask`).
    pub quit_requested: bool,
    /// The question up in the window, if any (`leave`), and the answer given
    /// to it, acted on at the end of the main window's frame.
    pub question: Option<Question>,
    answer: Option<leave::Answer>,
    /// A quit was agreed to (or needed no asking): the app stops what plays
    /// and ends.
    pub quit_now: bool,
    /// A save that failed, said in the window until read (`tell_save_failed`).
    save_failed: Option<String>,
    /// MIDI inputs that are connected now (set by the app every few seconds).
    pub midi_ports: Vec<String>,
    /// MIDI outputs that are connected now (set with the inputs).
    pub midi_out_ports: Vec<String>,
    /// Audio output devices that are connected now (set by the app when idle).
    pub audio_devices: Vec<String>,
    /// The audio input devices that are connected now.
    pub audio_input_devices: Vec<String>,
    /// The audition (`crate::audition`): a cue heard and seen here alone, by
    /// an engine of its own, never the show's.
    pub audition: crate::audition::Audition,
    /// The Audition window is open (Window ▸ Audition; an audition opens it).
    pub show_audition: bool,
    /// The audition's picture, made by the app each pass from its layers.
    pub audition_preview: Option<PreviewOutput>,
    /// A line the Audition window says (nothing standing by, a test running).
    pub audition_note: Option<String>,
    /// The cue a right-click menu opened on, and the selection and playhead
    /// before it selected that cue (`Action::MenuOpened`), for its Audition.
    menu_moved: Option<(CueId, Option<CueId>, Option<CueId>)>,
    /// Counts the show's edits: one more each time its serialised form is
    /// found changed (`draw`), so the audition copies it only then.
    show_revision: u64,
    /// The system's default audio output's name (set by the app's device
    /// scan), to tell it is the same card as a named one.
    pub default_audio_device: Option<String>,
    /// What the OSC and MIDI listeners are doing (set by the app).
    pub remote_status: RemoteStatus,
    /// The MIDI fader (by its place in the show's list) waiting to learn the
    /// next control change (`outside::midi_command`).
    /// With the show's epoch (`show_epoch`) it was asked on: see `outside::learning`.
    pub fader_learn: Option<(usize, u64)>,
    /// Values from outside that couldn't be set, said once (`outside::Said`).
    pub outside_said: crate::outside::Said,
    /// A problem with the OSC feedback address (set by the app).
    pub feedback_error: Option<String>,
    pub dirty: bool,
    /// Where the panes of the main window are (see `dock`), and the folder the
    /// layout is saved in (set by the app).
    pub layout: dock::Layout,
    /// What the cue list is searched for (empty = every cue shows).
    pub cue_filter: String,
    /// Show mode: edits to the show are refused, so nothing can be changed by
    /// accident during a performance. Edit mode has everything.
    pub show_mode: bool,
    /// Asking whether to leave show mode.
    pub confirm_edit_mode: bool,
    /// Put the cursor in the search box on the next frame.
    find_focus: bool,
    /// The search box has the keyboard (so Esc clears it, not panics).
    finding: bool,
    pub layout_dir: Option<PathBuf>,
    /// Settings of this computer (see `prefs`).
    pub prefs: crate::prefs::Prefs,
    /// The cue list's thumbnails and mini waveforms, made off this thread.
    pub cue_media: cue_media::CueMedia,
    /// Whether the media window is open, and what it last did.
    pub show_media: bool,
    /// Which page the settings pane shows (whether it is open is the layout's).
    pub settings_page: SettingsPage,
    /// The clip being made for lining sound up with picture.
    /// Whether the About window is open, and its logo (made when first needed).
    pub show_about: bool,
    /// Whether the keyboard shortcuts window (Help menu) is open.
    pub show_keys: bool,
    /// A display just added on the Displays page, scrolled into sight on its
    /// next drawing (and then let go).
    reveal_display: Cell<Option<OutputId>>,
    /// Every display's `display_label`, made at the start of each frame.
    display_labels: HashMap<OutputId, String>,
    /// Where the moved 3D stage screens are (`Engine::moved_screens`), made
    /// at the start of each frame, for pages without the engine (the 3D
    /// stage's *Now at*). A screen not here is at home.
    pub screens_now: Vec<(crate::stage3d::SurfaceId, crate::stage3d::Placement)>,
    about_logo: Option<egui::TextureHandle>,
    sync_clip: Option<std::sync::mpsc::Receiver<Result<PathBuf, String>>>,
    /// Videos being converted to Hap, by the cue they are for.
    conversions: Vec<(CueId, std::sync::mpsc::Receiver<Result<PathBuf, String>>)>,
    media_note: String,
    sync_note: String,
    /// Media being copied into one folder, in the background.
    collect_job: Option<CollectJob>,
    /// A search of this computer for the missing files.
    search: Option<relink::Search>,
    /// A search of a folder the operator chose, for the missing files.
    folder_search: Option<relink::FolderSearch>,
    /// The file dialog that is open, if any.
    dialog: Option<OpenDialog>,
    /// The dialog for picking slides, if open.
    slide_dialog: Option<SlideDialog>,
    /// The dialog for picking a presentation, the one being turned into
    /// pictures, and why one failed.
    deck_dialog: Option<DeckDialog>,
    deck_import: Option<DeckImport>,
    deck_error: Option<String>,
    /// A save being written, if any.
    saving: Option<SaveJob>,
    /// A save asked for while that one was being written: the latest asked
    /// for, started when it has finished.
    save_next: Option<NextSave>,
    /// Tests: called on the save's thread before it writes (a slow disk).
    #[cfg(test)]
    save_hold: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Tests: when set, a file dialog asked for is written down here
    /// instead of shown (`start_dialog`).
    #[cfg(test)]
    dialogs_asked: Option<Vec<DialogFor>>,
    /// The show as last serialised, for the unsaved-changes mark and the undo
    /// history, and when (egui time). It is redone when something may have
    /// changed it, not every frame: serialising a big show is over a
    /// millisecond.
    json: Option<String>,
    pub json_at: f64,
    /// Something outside `draw` (a remote command) changed the show.
    pub json_stale: bool,
    /// A drag on a popped-out inspector's waveform is held: the main window
    /// keeps its undo step open (`wave_edit`), by its own clock.
    pub wave_held: bool,
    /// The media files that aren't there, checked once a second on a thread of
    /// its own (a stat of a file on a network share that has gone can take
    /// seconds, and the cue list must not wait for it), and when that was
    /// asked, and the check being made.
    missing: HashSet<PathBuf>,
    missing_asked: Option<f64>,
    missing_check: Option<std::sync::mpsc::Receiver<MissingChecked>>,
    /// Image sequences' folders as the check last listed them (listed
    /// again only when a folder changes), and each sequence's frames on
    /// the disk then, by its pattern (its cue's `file`).
    seq_listing: std::sync::Arc<parking_lot::Mutex<crate::media::sequence::Listing>>,
    /// A picked picture is a frame of an image sequence: the question up.
    seq_question: Option<sequence_ui::SeqQuestion>,
    /// What a file dialog's thread found beside what it picked.
    seq_offer: sequence_ui::Offer,
    /// Sequences' folders as read for their cues' pages.
    seq_scans: sequence_ui::Scans,
    seq_disk: HashMap<PathBuf, crate::media::sequence::OnDisk>,
    /// The files the venue model reads beside it, as the check last listed
    /// them (listed again only when the model changes).
    venue_side: relink::VenueSide,
    /// The same for each model file the 3D stage's screens are made of.
    screen_sides: relink::ScreenSides,
    /// The cue waiting for the next key press to become its hotkey.
    pub capture_hotkey: Option<CueId>,
    /// Serialized show at last save/load, for unsaved-change detection.
    saved_json: Option<String>,
    /// What can be undone and redone.
    pub history: History,
    scroll_to_selected: bool,
    /// Test Mode (see `testmode`): its window and whatever it is doing.
    pub test: crate::testmode::TestMode,
    /// A test show is in place of the show: nothing may be saved, opened or edited.
    pub test_locked: bool,
    /// Model screens whose file's changed size was said in the log where
    /// it couldn't be written (`stage3d::model::size_changed_words`), each
    /// once: the Settings pane, where its row says so too, is inert in Show
    /// mode.
    pub model_sizes_said: HashSet<(crate::stage3d::SurfaceId, [u32; 6], u32)>,
    /// Between the parts of a Test Mode run: the user's show stays put aside
    /// (see `TestCarry`).
    pub test_carry: TestCarry,
    /// The timeline editor: whether it is wanted, what it shows, its zoom and drags.
    pub timeline: timeline::EditorState,
}

/// What a test show displaces, kept to put back exactly (see `begin_test`).
pub struct TestStash {
    show: Show,
    selected: Option<CueId>,
    show_path: Option<PathBuf>,
    dirty: bool,
    saved_json: Option<String>,
    json: Option<String>,
    history: History,
    show_mode: bool,
    cue_filter: String,
    lists: crate::engine::ListState,
    /// The user's show's `show_epoch` as it was put aside: copied properties
    /// from it are from the same show again when it is back.
    epoch: u64,
}

/// The parts of one Test Mode run (`testmode::sequence`) put the user's show
/// aside once and back once. While `keep` is set, `end_test` keeps the stash
/// here (`held`) and leaves the test show in place; the next `begin_test`
/// swaps in its test show and hands the same stash back. `release_test`
/// puts the show back for good.
#[derive(Default)]
pub struct TestCarry {
    /// A part is running that more parts follow.
    pub keep: bool,
    held: Option<TestStash>,
    /// A run of several parts is under way: a part makes no zip of its own.
    pub parts_run: bool,
}

/// Cues being dragged in the cue list.
struct DraggedCues(Vec<CueId>);

impl UiState {
    /// Which show is open: changes whenever another is opened or made
    /// (camera alignment ties its run and result to it).
    pub fn show_epoch(&self) -> u64 {
        self.show_epoch
    }

    /// Changes whenever the show was found edited (`show_revision`).
    pub fn show_revision(&self) -> u64 {
        self.show_revision
    }

    /// The show as last serialised: every assignment comes here, so a change
    /// counts as an edit (`show_revision`), whoever made it.
    pub fn set_json(&mut self, json: Option<String>) {
        if json != self.json {
            self.show_revision = self.show_revision.wrapping_add(1);
        }
        self.json = json;
    }

    /// The show serialised again now if something changed it while the window
    /// wasn't drawn (`json_stale`): the app, for a running audition.
    pub fn refresh_json(&mut self, show: &Show) {
        if self.json_stale {
            self.set_json(serde_json::to_string(show).ok());
            self.json_stale = false;
        }
    }

    /// The cues picked, in the order of the show (the one selected alone if
    /// there is no multiple selection; empty if none).
    pub fn selection(&self, show: &Show) -> Vec<CueId> {
        let Some(sel) = self.selected else {
            return Vec::new();
        };
        if self.multi_for != Some(sel) || self.multi.len() < 2 {
            return vec![sel];
        }
        let want: std::collections::HashSet<CueId> = self.multi.iter().copied().collect();
        show.cues
            .iter()
            .map(|c| c.id)
            .filter(|id| want.contains(id))
            .collect()
    }

    /// Let go of a multiple selection that `selected` has moved away from (it
    /// would come back if `selected` came to the same cue again).
    fn sync_selection(&mut self) {
        if self.multi_for != self.selected {
            self.forget_multi();
        }
    }

    /// Choose these cues; `primary` is the one the inspector shows.
    fn select_many(&mut self, ids: Vec<CueId>, primary: CueId) {
        self.selected = Some(primary);
        self.multi_for = self.selected;
        self.multi = ids;
    }

    /// After a panic while the controls were drawn: let go of what was open
    /// and chosen, since drawing one of those is what fell over, and the next
    /// frame would fall over the same way. The show, its unsaved changes and
    /// its undo history are not touched.
    pub fn after_panic(&mut self) {
        self.selected = None;
        self.forget_multi();
        self.scrubs.clear();
        self.group_drag = None;
        self.geometry_edit = None;
        self.area_edit = None;
        self.handle_sel.set(None);
        self.capture_hotkey = None;
        self.confirm_edit_mode = false;
        // (A crashed session's copy is still offered: answering is all that
        // keeps the autosave off it.)
        if !self.offering_recovery() {
            self.question = None;
        }
        self.answer = None;
        self.show_media = false;
        self.show_about = false;
        self.show_keys = false;
        self.stats_open = false;
        self.slide_dialog = None;
        self.deck_dialog = None;
        self.cue_filter.clear();
        self.timeline.let_go();
    }

    /// End a multiple selection.
    fn forget_multi(&mut self) {
        self.multi.clear();
        self.multi_for = None;
    }

    /// Put `test_show` in the place of the show and lock it. Everything about
    /// the show that the interface keeps (its file, unsaved-changes mark, undo
    /// history, selection, show mode, search, the playheads) is put aside in
    /// the returned stash, and `end_test` puts it all back. Nothing is written
    /// to disk either way; refuse to start with `test_refusal` first.
    pub fn begin_test(
        &mut self,
        show: &mut Show,
        engine: &mut Engine,
        test_show: Show,
    ) -> TestStash {
        engine.stop_all(0.0);
        // A part after the first: the user's show is already put aside.
        let held = self.test_carry.held.take();
        let stash = TestStash {
            show: std::mem::replace(show, test_show),
            selected: self.selected.take(),
            show_path: self.show_path.take(),
            dirty: self.dirty,
            saved_json: self.saved_json.take(),
            json: self.json.take(),
            history: std::mem::take(&mut self.history),
            show_mode: self.show_mode,
            cue_filter: std::mem::take(&mut self.cue_filter),
            lists: engine.take_list_state(),
            epoch: self.show_epoch,
        };
        // (Nothing is pasted into a test.)
        self.inspector.close_dialog();
        engine.set_paused(false);
        engine.playhead = show.cues.first().map(|c| c.id);
        self.selected = engine.playhead;
        self.forget_multi();
        self.show_epoch += 1;
        self.saved_json = serde_json::to_string(show).ok();
        if let Some(j) = &self.saved_json {
            self.history.reset(j.clone());
        }
        self.dirty = false;
        self.show_mode = true;
        self.confirm_edit_mode = false;
        // A question about leaving the user's show is not about the test's.
        // (A test doesn't start while one is up: `test_refusal_base`.)
        if !self.offering_recovery() {
            self.question = None;
        }
        self.answer = None;
        self.capture_hotkey = None;
        // Corners, an area or the multiview's layout being edited name the
        // user's displays, which the test's take the place of.
        self.geometry_edit = None;
        self.area_edit = None;
        self.multiview_editor = None;
        self.test_locked = true;
        // (The stash just made holds the last part's test show: let it go.)
        held.unwrap_or(stash)
    }

    /// Put the show back as `begin_test` found it; between the parts of a run
    /// (`TestCarry::keep`), keep it put aside and the test show in place.
    pub fn end_test(&mut self, show: &mut Show, engine: &mut Engine, stash: TestStash) {
        engine.stop_all(0.0);
        // The test's cues are not the show's start (`PlayState::started`).
        engine.show_opened();
        if self.test_carry.keep {
            self.test_carry.held = Some(stash);
            return;
        }
        *show = stash.show;
        engine.restore_list_state(stash.lists);
        self.selected = stash.selected;
        self.forget_multi();
        self.show_epoch += 1;
        self.inspector.restamp(stash.epoch, self.show_epoch);
        self.show_path = stash.show_path;
        self.dirty = stash.dirty;
        self.saved_json = stash.saved_json;
        self.set_json(stash.json);
        self.history = stash.history;
        self.show_mode = stash.show_mode;
        self.cue_filter = stash.cue_filter;
        self.confirm_edit_mode = false;
        self.test_locked = false;
        self.scrubs.clear();
        self.json_stale = true;
    }

    /// Whether the user's show is put aside between the parts of a run.
    pub fn holds_test(&self) -> bool {
        self.test_carry.held.is_some()
    }

    /// The user's show: the one put aside between the parts of a run, if one
    /// is, else `show` (no test show is in place).
    pub fn users_show<'a>(&'a self, show: &'a Show) -> &'a Show {
        self.test_carry.held.as_ref().map_or(show, |s| &s.show)
    }

    /// Put back for good a show kept between the parts of a run (if one is).
    pub fn release_test(&mut self, show: &mut Show, engine: &mut Engine) {
        self.test_carry.keep = false;
        if let Some(stash) = self.test_carry.held.take() {
            self.end_test(show, engine, stash);
        }
    }

    /// Why a test can't start now, if it can't. In a show network the tests
    /// run across it: started on the computer that runs the show, once every
    /// connected computer is in step (`testmode::fleet`).
    pub fn test_refusal(&self) -> Option<String> {
        if let Some(why) = self.test_refusal_base() {
            return Some(why.to_string());
        }
        let v = &self.net;
        if v.me.on && v.me.adopted() && !v.is_primary() {
            let who = v.following.as_ref().map_or_else(
                || "the computer that runs the show".to_string(),
                |f| f.name.clone(),
            );
            return Some(format!(
                "Tests are started from the computer that runs the show ({who}). A test started there plays on this computer too, and this computer measures itself for it."
            ));
        }
        if v.is_primary() {
            let waiting: Vec<&str> = v
                .peers
                .iter()
                .filter(|p| p.ours && p.connected)
                .filter(|p| !p.status.as_ref().is_some_and(|s| s.in_step))
                .map(|p| p.name.as_str())
                .collect();
            if !waiting.is_empty() {
                return Some(format!(
                    "Wait until every computer of the show network is in step ({}): {} not yet. The test plays on all of them.",
                    settings_path(SettingsPage::Network, None),
                    waiting.join(", ")
                ));
            }
        }
        None
    }

    /// Why the hardware decoding comparison can't start now: it is about
    /// one computer's own decoding, so it runs only on a computer alone.
    pub fn decode_refusal(&self) -> Option<String> {
        if let Some(why) = self.test_refusal_base() {
            return Some(why.to_string());
        }
        (self.net.me.on && (self.net.is_primary() || self.net.me.adopted())).then(|| {
            format!(
                "The hardware decoding comparison is about one computer's own decoding, so it runs on a computer alone: switch the show network off for a moment ({}) on the computer you want to compare, and back on afterwards.",
                settings_path(SettingsPage::Network, None)
            )
        })
    }

    /// Whether a crashed session's changes are being offered (`leave`): the
    /// autosave keeps off their file until the question is answered.
    pub fn offering_recovery(&self) -> bool {
        matches!(self.question, Some(Question::Recover(_)))
    }

    /// Why no test at all can start now (the show, a dialog), if one can't.
    pub fn test_refusal_base(&self) -> Option<&'static str> {
        if self.question.is_some() {
            Some("Answer the question in the window first.")
        } else if self.dirty {
            Some(
                "Save your show first: it has changes that aren't saved. (The test puts your show aside and brings it back, but a test is no time to risk unsaved work.)",
            )
        } else if self.saving.is_some() {
            Some("Your show is being saved; try again in a moment.")
        } else if self.dialog.is_some()
            || self.slide_dialog.is_some()
            || self.deck_dialog.is_some()
            || self.deck_import.is_some()
        {
            Some("Close the open file dialog first.")
        } else {
            None
        }
    }
}

impl UiState {
    /// Whether the settings pane is showing, docked or in a window of its own.
    pub fn settings_open(&self) -> bool {
        self.layout.is_open(Pane::Settings)
    }

    /// Open the media window if the show has files that can't be found.
    pub fn check_media(&mut self, show: &Show) {
        if !relink::missing_files(show).is_empty() {
            self.show_media = true;
        }
    }

    /// How many of the show's files can't be found (the cues', the venue
    /// model, the model screens' models and the files they read), from the
    /// last check.
    pub(crate) fn missing_count(&self, show: &Show) -> usize {
        relink::missing_among(show, &self.missing).len()
            + relink::venue_missing_among(show, &self.venue_side, &self.missing).len()
            + relink::screen_missing_among(show, &self.screen_sides, &self.missing).len()
            + relink::mpcdi_missing_among(show, &self.missing).len()
            + relink::templates_missing_among(show, &self.missing).len()
            + relink::mask_missing_among(show, &self.missing).len()
            + relink::variant_missing_among(show, &self.missing).len()
    }

    /// Treat `show` as the one on disk, for the unsaved-changes mark (used
    /// when a recovered copy is opened over the saved show).
    pub fn set_saved(&mut self, show: &Show) {
        self.saved_json = serde_json::to_string(show).ok();
    }

    fn editing(&self, q: Quad) -> bool {
        match q {
            Quad::Pin(id) | Quad::Mesh(id) => self.geometry_edit == Some(id),
            Quad::Area(id) => self.area_edit == Some(id),
        }
    }

    /// The selected handle, if its editor is still open.
    fn selected_handle(&self) -> Option<HandleSel> {
        self.handle_sel.get().filter(|s| self.editing(s.quad))
    }
}

/// A four-cornered shape with handles: an output's corner pin, or a sub
/// display's area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Quad {
    Pin(OutputId),
    Area(OutputId),
    /// An output's mesh warp, whose handles are its points (a handle's
    /// `corner` is the point's index in the mesh).
    Mesh(OutputId),
}

impl Quad {
    /// How far its corners may go, as fractions of the screen.
    fn range(self) -> RangeInclusive<f32> {
        match self {
            Quad::Pin(_) | Quad::Mesh(_) => -0.5..=1.5,
            Quad::Area(_) => 0.0..=1.0,
        }
    }
}

/// A selected corner of a shape, or with `corner: None` all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HandleSel {
    quad: Quad,
    corner: Option<usize>,
}

// The status colours, from the theme (`theme.rs`).
const GO_GREEN: Color32 = theme::GO;
const STOP_RED: Color32 = theme::STOP;
const PLAYING: Color32 = theme::PLAYING;
const PREWAIT: Color32 = theme::WAITING;
const PLAYHEAD: Color32 = theme::STANDBY;
const ROW_H: f32 = 26.0;
/// How far a group's children are indented in the cue list.
const CHILD_INDENT: f32 = 14.0;
/// Width of the fold arrow in front of a group's name.
const FOLD_W: f32 = 18.0;

enum Action {
    /// Copy and paste properties, cue templates (`inspector`).
    Inspector(inspector::Do),
    /// Asked of the show network (Settings ▸ Show network); the app passes it on.
    Net(crate::net::hub::NetAction),
    /// A media manager's message to one computer (its versions setting, a check).
    MediaTo(crate::net::node::NodeId, crate::net::proto::Msg),
    /// A folder added to the media manager's library.
    AddLibraryFolder(PathBuf),
    /// After a takeover: a sound output given by name to the old primary
    /// (the computer) is played by this one, the primary now, instead
    /// (`AudioOutputConfig::move_to`). Allowed in show mode: it puts the
    /// sound back in the middle of one.
    PlaySoundHere(AudioOutputId, crate::net::node::NodeId),
    /// *Put at*: a 3D stage screen jumps to a place (`Engine::put_screen`;
    /// a command on a show network's primary). Not an edit of the show, so
    /// allowed in show mode: it is the rehearsal and restart tool.
    PutScreen(crate::stage3d::SurfaceId, crate::stage3d::Placement),
    Go,
    /// Audition a cue (`crate::audition`), by itself, now: heard and seen
    /// here alone. Never an edit: allowed in Show mode and on a follower.
    AuditionCue(CueId),
    /// A cue's right-click menu's Audition: as `AuditionCue`, and the
    /// selection and playhead the right click moved are put back
    /// (`UiState::menu_moved`): an audition never moves standing-by.
    AuditionFromMenu(CueId),
    /// A cue's right-click menu opened on a cue outside the selection, which
    /// it is about to select: where the selection and playhead were.
    MenuOpened(CueId),
    /// Ctrl+Shift+A (Cmd+Shift+A on a Mac): audition the selected cue.
    AuditionSelected,
    /// Audition from the cue standing by, with what it continues into.
    AuditionFromHere,
    /// Stop a cue auditioning (its instance in the audition's engine).
    AuditionStop(u64),
    /// Stop an auditioned cue still waiting out its pre-wait.
    AuditionStopWaiting(CueId),
    AuditionStopAll,
    /// Window ▸ Audition.
    ToggleAudition,
    /// The Space key: on a timeline being worked on, its play/pause; else GO
    /// (`space_key`). With the timeline of an editor the pointer was over.
    Space(Option<crate::timeline::TimelineKey>),
    Panic,
    TogglePause,
    Select(CueId),
    SelectRelative(i32),
    AddCue(CueType),
    AddFiles(Vec<PathBuf>),
    /// Pick images for a new slide show, or for the slide show `Some(group)`.
    AskSlides(Option<CueId>),
    /// Choose a presentation to take the slides of a slide show from.
    AskDeck(Option<CueId>),
    /// A forward or back button (the arrow keys in show mode).
    Remote(Button),
    /// Pictures of a presentation's slides with their timing, into `group`
    /// or a new slide show.
    ImportSlides(
        Option<CueId>,
        (Option<CueId>, u32),
        String,
        Vec<(PathBuf, Option<f64>, Option<f64>)>,
        Advance,
    ),
    /// Images chosen for a slide show (a new one when no group).
    AddSlides(Option<CueId>, Vec<PathBuf>),
    /// Change a slide's own fade or duration (None = the show's).
    SetSlide(CueId, SlideField, Option<f64>),
    /// Move a slide up (-1) or down (+1) within its slide show.
    MoveSlide(CueId, i32),
    RemoveSlide(CueId),
    Delete,
    Duplicate,
    /// Keep a copy of the selected cues for Paste.
    Copy,
    /// Copy, then delete.
    Cut,
    /// Put the copied cues in after the selected cue (or into a selected group).
    Paste,
    Move(i32),
    /// Add a cue to the selection, or take it out (Ctrl/Cmd-click).
    ToggleSelect(CueId),
    /// Select every cue from the one selected to this one (Shift-click).
    SelectRange(CueId),
    /// Drop cues (dragged in the cue list) before, after or into a cue.
    MoveCues(Vec<CueId>, DropAt),
    New,
    Open,
    Save,
    SaveAs,
    FireSelected,
    /// Fire a cue (from its hotkey or the cart) without moving the playhead.
    FireCue(CueId),
    StopCue(CueId),
    FadeOutCue(CueId),
    /// Show or hide a pane.
    TogglePane(Pane),
    /// Show or hide the Overrides (Ctrl+Shift+O): its pane, and in the new
    /// interface the Operator view it is drawn in.
    ToggleOverrides,
    /// One more Preview pane (docked beside the first, or in a window of its
    /// own where there is no dock).
    NewPreview,
    /// Give a pane a window of its own, or put it back in the main window.
    PopOut(Pane),
    DockBack(Pane),
    ResetLayout,
    ToggleMedia,
    /// Open the settings at a page.
    OpenSettings(SettingsPage),
    CloseSettings,
    ToggleSettings,
    /// Switch between the panes and the new interface (kept for this computer).
    SetNewLayout(bool),
    /// The new interface's view (the strip's tabs, the Window menu).
    ShowView(modern::View),
    ToggleAbout,
    /// Open or close the keyboard shortcuts window.
    ToggleKeys,
    /// Show the log folder in the system's file browser.
    OpenLogFolder,
    ToggleTestMode,
    ToggleStats,
    /// Make the clip for checking the sync (about a second of work).
    MakeSyncClip,
    /// A cue for the sync clip, looping.
    AddSyncCue(PathBuf),
    /// Write the cue sheet (CSV or a web page, by the file's extension).
    ExportCueSheet(PathBuf),
    /// Look for the missing files in this folder.
    RelinkFolder(PathBuf),
    /// Point the cues that used this cue's file at another file.
    RelinkCue(CueId, PathBuf),
    /// Point the 3D stage's venue at its model's new place.
    RelinkVenue(PathBuf),
    /// Point the screens made of this model file at its new place.
    RelinkScreenModel(PathBuf, PathBuf),
    /// The displays' MPCDI file `.0` is now at `.1`.
    RelinkMpcdi(PathBuf, PathBuf),
    /// The cues' (and templates') mask file `.0` is now at `.1`.
    RelinkMask(PathBuf, PathBuf),
    /// A cue's (or template's) mask picture is this file.
    SetMaskFile(CueId, PathBuf),
    /// The cues' alternative file `.0` (`show::variants`) is now at `.1`.
    RelinkVariant(PathBuf, PathBuf),
    /// A cue's file for a choice of the variant set it follows (`.1`).
    SetVariantFile(CueId, u32, PathBuf),
    /// Put a variant set's choice in use (the top bar, the Settings page):
    /// cues started from then on play its files; what plays plays on. Not
    /// an edit refused in Show mode: switching is operating the show.
    ChooseVariant(u32, u32),
    /// Read the MPCDI file chosen for a display (on a thread), then use it.
    UseMpcdi(OutputId, PathBuf),
    /// A display's MPCDI file (None: stop using one).
    SetMpcdi(OutputId, Option<crate::show::MpcdiRef>),
    /// The file chosen for a display can't be used: why, for its row.
    MpcdiRefused(OutputId, String),
    /// Copy all the media into this folder.
    CollectMedia(PathBuf),
    /// Search this computer for the missing files by name.
    FindOnComputer,
    /// Take suggested replacements, as (file it was, file to use).
    RelinkMany(Vec<(PathBuf, PathBuf)>),
    /// Wait for a key press to use as this cue's hotkey (None: stop waiting).
    CaptureHotkey(Option<CueId>),
    SetHotkey(CueId, Option<String>),
    SetMidiNote(CueId, Option<u8>),
    /// Move a cue within its group (the timeline editor).
    SetPreWait(CueId, f64),
    StopSelected,
    FadeOutSelected,
    StopInstance(u64, f64),
    FadeOutInstance(u64),
    /// Jump a playing cue (by instance) to this many seconds from its start.
    Seek(u64, f64),
    /// Open a file dialog (if none is open); its answer comes back as one of
    /// the actions below.
    AskFile(DialogFor),
    /// An edit of the 3D stage asked for from a 3D view (`stage_edit`).
    Stage(stage_edit::StageEdit),
    /// The show chosen to open, and whether the show was edited meanwhile.
    OpenShowFile(PathBuf, bool),
    SaveShowTo(PathBuf),
    /// A new cue of this type, for this file (a picture that is a frame of
    /// an image sequence asks first: `sequence_ui::SeqQuestion`).
    AddCueFile(CueType, PathBuf),
    /// The same, without asking.
    AddCueFileAsIs(CueType, PathBuf),
    /// A new video cue of an image sequence: its pattern and its frames.
    AddSequence(PathBuf, crate::show::ImageSequence),
    /// A new cue of the image sequence this picture (or folder) holds, as
    /// the dialog's thread found it (`sequence_ui::look_beside`).
    AddSequenceFrom(PathBuf),
    /// This cue now plays this file.
    SetCueFile(CueId, PathBuf),
    /// This display's recording goes into this folder (`DialogFor::RecordFolder`).
    SetRecordFolder(OutputId, PathBuf),
    /// Make a Hap copy of the cue's video, and play that instead.
    ConvertToHap(CueId, HapKind),
    EditGeometry(Option<OutputId>),
    EditArea(Option<OutputId>),
    /// Move the selected handle by this many screen pixels.
    Nudge(Vec2),
    /// Move the selected pictures by this many display pixels (the arrow
    /// keys after a click in a preview: `preview_edit`).
    NudgePicture(Vec2),
    AddSubDisplay(OutputId),
    AddDisplay,
    /// A canvas: a display with no monitor, for a screen of the 3D stage to
    /// show (`Show::add_canvas`).
    AddCanvas,
    /// Screen (second) shows display (first)'s whole picture.
    PutOnScreen(OutputId, crate::stage3d::SurfaceId),
    /// Open Settings ▸ 3D stage at this screen.
    OpenScreen(crate::stage3d::SurfaceId),
    /// Open Settings ▸ 3D stage at this projector.
    OpenProjector(crate::stage3d::ProjectorId),
    /// Two projectors that share a wide picture, with fading edges.
    AddBlendedPair,
    /// Open the camera alignment window (`align_ui`).
    OpenAlign,
    /// Write the solved camera alignment into the show (`align::session::apply`).
    ApplyAlignment,
    /// Write the projectors the camera alignment placed on the 3D stage into
    /// the show (`align::place::apply`).
    PlaceOnStage,
    /// Make a display show part of another's picture (or its own again).
    ShowPartOf(OutputId, Option<OutputId>),
    SetTransition(CueId, Transition),
    /// Arm or disarm a cue.
    SetArmed(CueId, bool),
    /// Flip the selected cue between armed and disarmed.
    ToggleArmed,
    /// Flag a cue to come back to, or take its flag off (`Cue::flagged`).
    SetFlagged(CueId, bool),
    /// Flag the selected cues, or take their flags off (the first's opposite).
    ToggleFlagged,
    /// Select the next flagged cue in the list being worked, going round.
    NextFlagged,
    /// Take every cue's flag off (one undo step).
    ClearFlags,
    /// Forget which cues have played (the list's played marks).
    ClearPlayed,
    /// Collapse or expand a group in the cue list.
    ToggleGroup(CueId),
    /// Wrap a cue in a new group.
    GroupCue(CueId),
    /// Dissolve a group; its children stay.
    Ungroup(CueId),
    /// Move a cue into the end of a group (cue, group).
    MoveIntoGroup(CueId, CueId),
    MoveOutOfGroup(CueId),
    RemoveOutput(OutputId),
    AddAudioOutput,
    RemoveAudioOutput(AudioOutputId),
    /// A new bus (`show::buses`).
    AddBus,
    RemoveBus(BusId),
    /// A bus a fade cue moved back at its own level (live: not an edit).
    ResetBus(BusId),
    /// Move an override master (`crate::masters`): its level and/or its mute
    /// or black. Live, never an edit: works in Show mode, no undo step.
    SetMaster(crate::masters::Master, Option<f32>, Option<bool>),
    /// An override master back to normal.
    ResetMaster(crate::masters::Master),
    Undo,
    Redo,
    Quit,
    /// Label a cue with a colour (None: take it off).
    SetColor(CueId, Option<CueColor>),
    /// Work another cue list (its tab).
    SelectList(u32),
    AddList,
    RenameList(u32, String),
    RemoveList(u32),
    /// Move a cue (a group with its children) to the end of another list.
    MoveToList(CueId, u32),
    /// GO on a cue list (by its place in the tabs, from 1) without making it the one being worked.
    GoList(u32),
    /// Number the cues 1, 2, 3 down the list.
    Renumber,
    /// Refuse (or allow again) edits to the show.
    ToggleShowMode,
    /// Go to show mode (true) or edit mode (false), without asking.
    SetShowMode(bool),
    /// Go to the search box.
    FocusFind,
    /// Something the timeline editor asks for.
    Timeline(timeline::TimelineAction),
}

impl Action {
    /// An audition's (`ui/audition.rs`): it changes nothing of the show.
    fn is_audition(&self) -> bool {
        matches!(
            self,
            Action::AuditionCue(_)
                | Action::AuditionFromMenu(_)
                | Action::AuditionSelected
                | Action::AuditionFromHere
                | Action::AuditionStop(_)
                | Action::AuditionStopWaiting(_)
                | Action::AuditionStopAll
                | Action::ToggleAudition
        )
    }

    /// Whether this changes the show (or replaces it), and so is refused in show mode.
    fn edits_the_show(&self) -> bool {
        if let Action::Inspector(d) = self {
            return d.edits_the_show();
        }
        if let Action::Stage(e) = self {
            return e.edits_the_show();
        }
        if let Action::Timeline(a) = self {
            return a.edits_the_show();
        }
        matches!(
            self,
            Action::AddCue(_)
                | Action::AddFiles(_)
                | Action::AskSlides(_)
                | Action::AskDeck(_)
                | Action::ImportSlides(..)
                | Action::AddSlides(..)
                | Action::SetSlide(..)
                | Action::MoveSlide(..)
                | Action::RemoveSlide(_)
                | Action::Delete
                | Action::Duplicate
                | Action::Cut
                | Action::Paste
                | Action::Move(_)
                | Action::MoveCues(..)
                | Action::AddSyncCue(_)
                | Action::RelinkFolder(_)
                | Action::AddLibraryFolder(_)
                | Action::RelinkCue(..)
                | Action::RelinkVenue(_)
                | Action::RelinkScreenModel(..)
                | Action::RelinkMpcdi(..)
                | Action::RelinkMask(..)
                | Action::SetMaskFile(..)
                | Action::RelinkVariant(..)
                | Action::SetVariantFile(..)
                | Action::UseMpcdi(..)
                | Action::SetMpcdi(..)
                | Action::CollectMedia(_)
                | Action::RelinkMany(_)
                | Action::SetHotkey(..)
                | Action::SetMidiNote(..)
                | Action::SetPreWait(..)
                | Action::AddCueFile(..)
                | Action::AddCueFileAsIs(..)
                | Action::AddSequence(..)
                | Action::AddSequenceFrom(_)
                | Action::SetCueFile(..)
                | Action::SetRecordFolder(..)
                | Action::ConvertToHap(..)
                | Action::AddSubDisplay(_)
                | Action::AddDisplay
                | Action::AddCanvas
                | Action::PutOnScreen(..)
                | Action::AddBlendedPair
                | Action::ApplyAlignment
                | Action::PlaceOnStage
                | Action::ShowPartOf(..)
                | Action::SetTransition(..)
                | Action::GroupCue(_)
                | Action::Ungroup(_)
                | Action::MoveIntoGroup(..)
                | Action::MoveOutOfGroup(_)
                | Action::RemoveOutput(_)
                | Action::AddAudioOutput
                | Action::RemoveAudioOutput(_)
                | Action::AddBus
                | Action::RemoveBus(_)
                | Action::Undo
                | Action::Redo
                | Action::SetColor(..)
                | Action::AddList
                | Action::RenameList(..)
                | Action::RemoveList(..)
                | Action::MoveToList(..)
                | Action::Renumber
                | Action::New
                | Action::Open
                | Action::SetArmed(..)
                | Action::ToggleArmed
                | Action::SetFlagged(..)
                | Action::ToggleFlagged
                | Action::ClearFlags
                | Action::EditGeometry(Some(_))
                | Action::EditArea(Some(_))
                | Action::Nudge(_)
                | Action::NudgePicture(_)
                | Action::OpenShowFile(..)
        )
    }
}

/// egui's fonts with its monospace font (Hack) added last to the proportional family, so the
/// characters the default text font lacks are drawn rather than boxes: the "▸" of every
/// `settings::path` pointer and the arrows of shortcuts such as "Ctrl+↑".
pub fn fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let mono = fonts
        .families
        .get(&egui::FontFamily::Monospace)
        .and_then(|f| f.first().cloned());
    if let Some(mono) = mono {
        let prop = fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default();
        if !prop.contains(&mono) {
            prop.push(mono);
        }
    }
    fonts
}

pub fn setup_style(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    theme::apply(ctx);
}

pub fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() {
        return "∞".into();
    }
    let s = secs.max(0.0);
    let m = (s / 60.0).floor();
    format!("{}:{:04.1}", m as i64, s - m * 60.0)
}

fn cue_label(c: &Cue) -> String {
    format!("{} · {}", c.number, c.name)
}

/// What GO will do when that is not firing the next cue: carry a timeline on
/// that waits for it, run (or not) the timeline list being worked, or the next
/// slide (`Engine::go_plan`, which GO follows): what it does and, when known,
/// what comes next on it.
fn go_readout(show: &Show, engine: &mut Engine) -> Option<(String, Option<String>)> {
    timeline::list_tab::go_readout(show, engine)
}

pub fn draw(ui: &mut Ui, show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    st.sync_selection();
    st.drawing_in = None;
    // A line-up in progress that may not go on (Show mode, a test, a
    // follower, its projector gone) is put away whether or not the 3D
    // stage page is drawn.
    stage_lineup::tend(show, st);
    st.display_labels = display_labels(show);
    st.screens_now = engine.moved_screens();
    // A screen on its way: drawn again, so where it is keeps up.
    if engine.screens_moving() {
        ui.ctx().request_repaint();
    }
    st.note_preview_panes();
    preview_edit::gather(show, engine, st);
    if st.saved_json.is_none() {
        st.saved_json = serde_json::to_string(show).ok();
    }
    if !st.history.started()
        && let Ok(json) = serde_json::to_string(show)
    {
        st.history.reset(json);
    }
    let mut actions: Vec<Action> = Vec::new();
    // What a 3D view asked for (it has no `actions` of its own).
    actions.append(&mut st.stage.actions);
    // Model files read for new screens.
    actions.extend(stage_edit::take_imports(st));
    // MPCDI files read for displays.
    actions.extend(mpcdi_ui::take_imports(st, show));
    if let Some(path) = st.handed_show.take() {
        actions.push(Action::OpenShowFile(path, true));
    }
    poll_collect(ui.ctx(), show, st);
    poll_folder_search(ui.ctx(), show, st);
    poll_dialog(ui.ctx(), show, st, &mut actions);
    poll_slide_dialog(ui.ctx(), st, &mut actions);
    poll_deck(ui.ctx(), st, &mut actions);
    deck_window(ui.ctx(), st);
    network::identify(ui.ctx(), st);
    poll_save(ui.ctx(), engine, st);
    refresh_missing(ui.ctx(), show, st);
    // The close button (or a Mac's app menu): asked about in the window.
    if std::mem::take(&mut st.quit_requested) {
        leave::ask(leave::Leave::Quit, show, engine, st);
    }
    // Before the keys, so that Esc answers it (and isn't also the panic key).
    leave::window(ui.ctx(), engine, st);
    // The same for the question about an image sequence.
    sequence_ui::question(ui.ctx(), st, &mut actions);
    // A computer following a primary is locked: the show is run from there.
    let locked = network::locked(st);
    // A model screen whose file has changed size: written into the show
    // where it may be edited (said on its row where it can't). Not a step
    // of its own in the undo history: undoing past it would only write it
    // again, and lose what could be redone.
    // (Where it can't be, said once in the log too.)
    match stage_edit::model_sizes_held(st) {
        None => {
            if crate::stage3d::model::bring_sizes_up_to_date(
                &mut show.stage3d,
                &st.stage.model_status,
            ) {
                if let Ok(json) = serde_json::to_string(show) {
                    st.history.absorb(json);
                }
                st.json_stale = true;
            }
        }
        Some(held) => {
            use crate::stage3d::model::{size_changed_words, sizes_changed};
            for (id, now, tris) in sizes_changed(&show.stage3d, &st.stage.model_status) {
                let bits = [0, 1, 2, 3, 4, 5].map(|i| now[i / 3][i % 3].to_bits());
                if st.model_sizes_said.insert((id, bits, tris))
                    && let Some(s) = show.stage3d.surface(id)
                {
                    engine.problem(format!(
                        "Screen {}: {}",
                        s.name,
                        size_changed_words(now, tris, held)
                    ));
                }
            }
        }
    }
    if !locked {
        keyboard(ui.ctx(), show, st, &mut actions);
        leave::keys_behind(st, &mut actions);
    } else {
        // A follower's keys: an audition, heard here alone, and Esc, which
        // stops its auditions.
        ui.ctx().input_mut(|i| {
            if fresh_key(i, AUDITION_KEYS, Key::A) {
                actions.push(Action::AuditionSelected);
            }
            if fresh_key(i, egui::Modifiers::NONE, Key::Escape) {
                actions.push(Action::AuditionStopAll);
            }
            if fresh_key(i, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::O) {
                actions.push(Action::ToggleOverrides);
            }
        });
    }
    timeline::next_pass(st);

    let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect()
    });
    if !dropped.is_empty() {
        actions.push(Action::AddFiles(dropped));
    }

    // Conversions that have finished: the cue plays the copy.
    st.conversions.retain(|(id, rx)| match rx.try_recv() {
        Ok(Ok(path)) => {
            engine.log(format!("Converted: now playing {}", path.display()));
            actions.push(Action::SetCueFile(*id, path));
            false
        }
        Ok(Err(e)) => {
            engine.log(format!("Conversion failed: {e}"));
            false
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => true,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
    });
    if !st.conversions.is_empty() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }

    // Slides are timed from the slide show's settings, so anything that moves
    // them (an undo, a drag in the cue list) keeps them in step.
    if show.relay_slides() {
        st.json_stale = true;
    }
    if locked {
        egui::Panel::top("net_locked")
            .show(ui, |ui| network::locked_banner(ui, show, st, &mut actions));
        ui.disable();
    }
    egui::Panel::top("menu").show(ui, |ui| menu_bar(ui, show, st, &mut actions));
    newer_file::strip(ui, st, &mut actions);
    let modern = st.prefs.new_layout;
    if !modern {
        egui::Panel::top("transport")
            .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(10))
            .show(ui, |ui| transport(ui, show, engine, st, &mut actions));
    }
    egui::Panel::bottom("status").show(ui, |ui| status_bar(ui, show, engine, st));
    if modern {
        modern::draw(ui, show, engine, st, &mut actions);
    } else if timeline::workspace::replaces_panes(st) {
        timeline::workspace::draw(ui, show, engine, st, &mut actions);
    } else {
        dock_area(ui, show, engine, st, &mut actions);
    }
    preview_edit::take_actions(st, &mut actions);
    preview_edit::end_frame(ui.ctx(), st);
    media_window(
        ui.ctx(),
        show,
        &mut engine.probe,
        engine.ff.as_ref(),
        st,
        &mut actions,
    );
    align_ui::window(ui.ctx(), show, engine, st, &mut actions);
    about_window(ui.ctx(), st);
    keys::window(ui.ctx(), st);
    inspector::window(ui.ctx(), show, st, &mut actions, None);
    crate::testmode::gui::window(ui.ctx(), engine, st);
    crate::testmode::gui::stats_window(ui.ctx(), st);
    audition::window(ui.ctx(), show, st, &mut actions);
    if st.confirm_edit_mode {
        egui::Window::new("Leave show mode?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ui.ctx(), |ui| {
                ui.label("Cues, settings and files can be changed again.");
                ui.horizontal(|ui| {
                    if ui.button("Stay in show mode").clicked() {
                        st.confirm_edit_mode = false;
                    }
                    if ui.button("Edit mode").clicked() {
                        actions.push(Action::SetShowMode(false));
                    }
                });
            });
    }

    if std::mem::take(&mut st.want_new_preview) {
        actions.push(Action::NewPreview);
    }
    // A follower does nothing but what the network asks of it, and auditions
    // (heard here alone, never sent). Its Esc and STOP ALL stop its auditions
    // (the house is the primary's to stop).
    if locked {
        actions = actions
            .into_iter()
            .filter_map(|a| match a {
                Action::Panic => Some(Action::AuditionStopAll),
                // The Overrides may be looked at (the primary's masters,
                // greyed): only shown or hidden here, never moved.
                a if matches!(a, Action::Net(_) | Action::ToggleOverrides) || a.is_audition() => {
                    Some(a)
                }
                _ => None,
            })
            .collect();
    }
    // Actions change state after this frame was laid out; show the result now
    // rather than on the next mouse move.
    let acted = !actions.is_empty();
    // A picture being dragged on a preview stays one step through a GO or a
    // hotkey; an action that edits the show ends it first.
    let mid_drag = preview_edit::before_actions(show, st, &actions, ui.ctx().input(|i| i.time));
    if acted {
        ui.ctx().request_repaint();
        // What an action changes is a step of its own, not part of the edit before.
        if !mid_drag {
            st.history.end_burst();
        }
    }
    for a in actions {
        apply(a, show, engine, st);
    }

    let (now, input) = ui.ctx().input(|i| (i.time, editing_input(i)));
    // A picture dragged on a preview is one step: kept open while held
    // (still or not), closed once let go and seen.
    let dragged = st.preview_edit.take_done();
    let acted = acted && !mid_drag;
    if st.preview_edit.dragging() {
        st.history.hold(now);
    }
    // The waveform editor's press is a step of its own; its drag is one step.
    let wave = wave_edit::take_undo(ui.ctx());
    if wave.pressed {
        st.history.end_burst();
    }
    if wave.dragging || std::mem::take(&mut st.wave_held) {
        st.history.hold(now);
    }
    if json_due(
        st.json.is_some(),
        st.json_stale || acted || dragged,
        input,
        now - st.json_at,
    ) {
        st.set_json(serde_json::to_string(show).ok());
        st.json_at = now;
        st.json_stale = false;
    }
    // An edit (a group's mode, a move) can leave the playhead on a child
    // GO doesn't go through: it goes to its group.
    engine.keep_playheads_on_stops(show);
    // A follower's show is the primary's: an edit made here (a field the
    // locked window let through) is put back at once.
    if locked
        && st.json.is_some()
        && st.json != st.saved_json
        && let Some(saved) = st.saved_json.clone()
        && let Ok(back) = serde_json::from_str::<Show>(&saved)
    {
        *show = back;
        st.set_json(Some(saved));
    }
    st.dirty = st.json != st.saved_json;
    if let Some(json) = st.json.take() {
        track_history(st, &json, now, acted || dragged);
        st.json = Some(json);
    }
    leave::settle(show, engine, st);
}

/// How long the show may go without being looked at for changes (seconds).
const JSON_EVERY: f64 = 0.25;

/// Whether the show should be serialised again now: if it never has been, if
/// something is known to have changed it, if the operator is doing something
/// that can (anything but moving the mouse about), or, so that nothing is
/// missed, every so often.
fn json_due(have: bool, changed: bool, input: bool, age: f64) -> bool {
    !have || changed || input || age >= JSON_EVERY
}

/// Whether this frame has input that can edit the show: a button held (a
/// slider or a drag), a key, text, a click. Just moving the mouse doesn't.
fn editing_input(i: &egui::InputState) -> bool {
    i.pointer.any_down()
        || i.events.iter().any(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::MouseMoved(_)
                    | egui::Event::PointerGone
            )
        })
}

/// Tell the undo history what the show looks like after this frame.
fn track_history(st: &mut UiState, json: &str, now: f64, acted: bool) {
    st.history.observe(json, now);
    if acted {
        st.history.end_burst();
    }
}

/// Switch to a show from the undo history, keeping the selection and the
/// playhead on cues that still exist.
fn restore(json: &str, show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    match serde_json::from_str::<Show>(json) {
        Ok(mut back) => {
            // A variant switch is operating, not editing (like the playhead):
            // undo and redo leave the choices in use as they are, and the
            // history takes the show so (`variants_ui::keep_choices`).
            if variants_ui::keep_choices(show, &mut back)
                && let Ok(json) = serde_json::to_string(&back)
            {
                st.history.absorb(json);
            }
            *show = back;
            st.json_stale = true;
            engine.sync_lists(show);
            // A playhead is on a cue of the list being worked.
            if engine
                .playhead
                .is_some_and(|id| show.cue(id).is_none_or(|c| c.list != engine.active_list))
            {
                engine.playhead = show.cues.first().map(|c| c.id);
            }
            if st.selected.is_some_and(|id| show.cue(id).is_none()) {
                st.selected = engine.playhead;
            }
            st.forget_multi();
            st.capture_hotkey = None;
        }
        Err(e) => engine.log(format!("Could not restore that step: {e}")),
    }
}

/// Keys a cue can take as its hotkey: letters (except the transport's P and
/// A), digits and function keys. Everything else already means something.
pub fn hotkey_allowed(key: Key) -> bool {
    let name = key.name();
    let letter = name.len() == 1 && name.chars().all(|c| c.is_ascii_uppercase());
    let digit = name.len() == 1 && name.chars().all(|c| c.is_ascii_digit());
    let function = key
        .name()
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)));
    (letter && !matches!(key, Key::P | Key::A)) || digit || function
}

/// Take a key press, acting only on a fresh one. The repeats of a key held
/// down are taken too, but ignored, so holding Space doesn't GO again and
/// again and a held Esc can't turn the panic fade into an instant stop.
fn fresh_key(i: &mut egui::InputState, modifiers: egui::Modifiers, key: Key) -> bool {
    let fresh = i.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers: m, .. }
            if *k == key && m.matches_logically(modifiers))
    });
    i.consume_key(modifiers, key) && fresh
}

fn keyboard(ctx: &egui::Context, show: &Show, st: &UiState, actions: &mut Vec<Action>) {
    if let Some(id) = st.capture_hotkey {
        // Waiting for the key to bind: nothing else reacts meanwhile.
        ctx.input_mut(|i| {
            let pressed = i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command && !modifiers.alt => Some(*key),
                _ => None,
            });
            match pressed {
                Some(Key::Escape) => actions.push(Action::CaptureHotkey(None)),
                Some(key) if hotkey_allowed(key) => {
                    actions.push(Action::SetHotkey(id, Some(key.name().to_string())));
                }
                _ => {}
            }
            if pressed.is_some() {
                i.events.clear();
            }
        });
        return;
    }
    let typing = ctx.egui_wants_keyboard_input();
    let nudging = st.selected_handle().is_some();
    let picture_nudging = !nudging && preview_edit::nudges(show, st);
    // Put something on the system clipboard when cues are copied: the window system
    // sends a paste only when the clipboard holds some text.
    let mut put_on_clipboard = false;
    ctx.input_mut(|i| {
        // The paste dialog open: Esc closes it (the fade-out is the next Esc).
        let dialog = st.inspector.is_pasting();
        if fresh_key(i, egui::Modifiers::NONE, Key::Escape) {
            if dialog {
                actions.push(Action::Inspector(inspector::Do::CancelPaste));
            } else if !st.finding {
                actions.push(Action::Panic);
            }
        }
        // Before Ctrl+S, which also matches with Shift held.
        if fresh_key(i, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::S) {
            actions.push(Action::SaveAs);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::S) {
            actions.push(Action::Save);
        }
        // Before Ctrl+O, which also matches with Shift held.
        if fresh_key(i, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::O) {
            actions.push(Action::ToggleOverrides);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::O) {
            actions.push(Action::Open);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::N) {
            actions.push(Action::New);
        }
        // (On a Mac, Cmd+Q is the app menu's: `macwin::ask_before_quitting`.)
        if fresh_key(i, egui::Modifiers::COMMAND, Key::Q) {
            actions.push(Action::Quit);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::Comma) {
            actions.push(Action::ToggleSettings);
        }
        if fresh_key(i, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::L) {
            actions.push(Action::ToggleShowMode);
        }
        // Before Ctrl+F, which also matches with Shift held (and so that
        // Find doesn't take it while typing).
        let flag = fresh_key(i, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F);
        if fresh_key(i, egui::Modifiers::COMMAND, Key::F) {
            actions.push(Action::FocusFind);
        }
        if typing {
            // A text box has its own undo.
            return;
        }
        // Before Ctrl+Z, which also matches with Shift held.
        // (Consumed with the dialog open too, and nothing done.)
        if (i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z)
            || i.consume_key(egui::Modifiers::COMMAND, Key::Y))
            && !dialog
        {
            actions.push(Action::Redo);
        }
        if i.consume_key(egui::Modifiers::COMMAND, Key::Z) && !dialog {
            actions.push(Action::Undo);
        }
        // Ctrl+C, X and V arrive as events of their own, not as keys.
        let (mut copy, mut cut, mut paste) = (false, false, false);
        i.events.retain(|e| match e {
            egui::Event::Copy => {
                copy = true;
                false
            }
            egui::Event::Cut => {
                cut = true;
                false
            }
            egui::Event::Paste(_) => {
                paste = true;
                false
            }
            _ => true,
        });
        // With Alt (Option on a Mac): a cue's properties, not the cue. (egui
        // sends Ctrl+Alt+C and V as a copy and a paste; Alt is in the modifiers.)
        let props = i.modifiers.alt;
        // (Ctrl+Alt+X cuts nothing, so it leaves the clipboard alone.)
        // Behind the paste dialog nothing is copied, cut or pasted.
        let copy = copy && !dialog;
        let cut = cut && !props && !dialog;
        let paste = paste && !dialog;
        put_on_clipboard = copy || cut;
        if copy {
            actions.push(if props {
                Action::Inspector(inspector::Do::CopyProperties(None))
            } else {
                Action::Copy
            });
        }
        if cut {
            actions.push(Action::Cut);
        }
        if paste {
            actions.push(if props {
                Action::Inspector(inspector::Do::AskPasteProperties)
            } else {
                Action::Paste
            });
        }
        // Behind the paste dialog nothing acts on the cues picked (below,
        // each `!dialog`); what runs the show (GO, Space, P, hotkeys, the
        // presenter's keys, audition) does.
        if nudging && !dialog {
            // The arrow keys move the selected corner: 1 px, or 5 px with Shift.
            let mut d = Vec2::ZERO;
            i.events.retain(|e| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = e
                else {
                    return true;
                };
                if modifiers.command || modifiers.alt {
                    return true;
                }
                let n = if modifiers.shift { 5.0 } else { 1.0 };
                d += match key {
                    Key::ArrowLeft => Vec2::new(-n, 0.0),
                    Key::ArrowRight => Vec2::new(n, 0.0),
                    Key::ArrowUp => Vec2::new(0.0, -n),
                    Key::ArrowDown => Vec2::new(0.0, n),
                    _ => return true,
                };
                false
            });
            if d != Vec2::ZERO {
                actions.push(Action::Nudge(d));
            }
        } else if picture_nudging {
            // The arrow keys move the selected pictures: 1 display pixel, or
            // 10 with Shift.
            let mut d = Vec2::ZERO;
            i.events.retain(|e| {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = e
                else {
                    return true;
                };
                if modifiers.command || modifiers.alt {
                    return true;
                }
                let n = if modifiers.shift { 10.0 } else { 1.0 };
                d += match key {
                    Key::ArrowLeft => Vec2::new(-n, 0.0),
                    Key::ArrowRight => Vec2::new(n, 0.0),
                    Key::ArrowUp => Vec2::new(0.0, -n),
                    Key::ArrowDown => Vec2::new(0.0, n),
                    _ => return true,
                };
                false
            });
            if d != Vec2::ZERO {
                actions.push(Action::NudgePicture(d));
            }
        }
        // Hotkeys fire their cue wherever the playhead is.
        if show.cues.iter().any(|c| c.hotkey.is_some()) {
            for key in i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !modifiers.command && !modifiers.alt => Some(*key),
                    _ => None,
                })
                .collect::<Vec<_>>()
            {
                if let Some(id) = hotkey_cue(show, st, key, egui::Modifiers::NONE) {
                    i.consume_key(egui::Modifiers::NONE, key);
                    i.consume_key(egui::Modifiers::SHIFT, key);
                    actions.push(Action::FireCue(id));
                }
            }
        }
        // Space plays and pauses a timeline being worked on, else it is GO
        // (`space_key`); 0 (either one) is GO everywhere.
        if fresh_key(i, egui::Modifiers::NONE, Key::Space) {
            actions.push(Action::Space(timeline::hovered_editor(st)));
        }
        if fresh_key(i, egui::Modifiers::NONE, Key::Num0) {
            actions.push(Action::Go);
        }
        // Show mode leaves the arrows free: Right and Page Down are what a
        // presenter's remote sends for forward, Left and Page Up for back.
        // (Not while a corner is being nudged, and a text box took them above.)
        if st.show_mode && !nudging {
            for key in [Key::ArrowRight, Key::PageDown] {
                if fresh_key(i, egui::Modifiers::NONE, key) {
                    actions.push(Action::Remote(Button::Go));
                }
            }
            for key in [Key::ArrowLeft, Key::PageUp] {
                if fresh_key(i, egui::Modifiers::NONE, key) {
                    actions.push(Action::Remote(Button::Back));
                }
            }
        }
        if fresh_key(i, egui::Modifiers::NONE, Key::P) {
            actions.push(Action::TogglePause);
        }
        // Ctrl+Shift+A auditions the selected cue (QLab's is ⌥Space, which
        // most systems keep for the window menu, and a Space chord is one
        // dropped key from a GO). Before A, which arms.
        if fresh_key(i, AUDITION_KEYS, Key::A) {
            actions.push(Action::AuditionSelected);
        }
        // (Consumed behind the dialog too, and nothing done.)
        if fresh_key(i, egui::Modifiers::NONE, Key::A) && !dialog {
            actions.push(Action::ToggleArmed);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::D) && !dialog {
            actions.push(Action::Duplicate);
        }
        // Flag the selected cues (or take it off); step to the next flagged.
        if flag && !dialog {
            actions.push(Action::ToggleFlagged);
        }
        if fresh_key(i, egui::Modifiers::COMMAND, Key::G) && !dialog {
            actions.push(Action::NextFlagged);
        }
        if i.consume_key(egui::Modifiers::COMMAND, Key::ArrowUp) && !dialog {
            actions.push(Action::Move(-1));
        }
        if i.consume_key(egui::Modifiers::COMMAND, Key::ArrowDown) && !dialog {
            actions.push(Action::Move(1));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) && !dialog {
            actions.push(Action::SelectRelative(-1));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) && !dialog {
            actions.push(Action::SelectRelative(1));
        }
        if (fresh_key(i, egui::Modifiers::NONE, Key::Delete)
            || fresh_key(i, egui::Modifiers::COMMAND, Key::Backspace))
            && !dialog
        {
            actions.push(Action::Delete);
        }
    });
    if put_on_clipboard {
        ctx.copy_text("NewQ cues".to_string());
    }
}

/// The content of one pane, wherever it is: in the main window's dock or in a
/// window of its own.
fn pane_ui(
    ui: &mut Ui,
    pane: Pane,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    let scrolled = |ui: &mut Ui, body: &mut dyn FnMut(&mut Ui)| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| body(ui));
    };
    match pane {
        Pane::Cues => cue_list(ui, show, engine, st, actions),
        // (The inspector scrolls its tabs itself, under its header.)
        Pane::Inspector => {
            let locked = st.show_mode;
            ui.add_enabled_ui(!locked, |ui| inspector(ui, show, engine, st, actions));
        }
        Pane::Cart => scrolled(ui, &mut |ui| cart(ui, show, engine, actions)),
        Pane::Preview(n) => scrolled(ui, &mut |ui| output_previews(ui, show, st, true, n)),
        Pane::Active => scrolled(ui, &mut |ui| active_panel(ui, show, engine, st, actions)),
        Pane::Settings => {
            let locked = st.show_mode;
            ui.add_enabled_ui(!locked, |ui| {
                settings::settings_view(ui, show, engine, st, actions)
            });
        }
        Pane::Timeline => timeline::pane(ui, show, engine, st, actions),
        Pane::Overrides => scrolled(ui, &mut |ui| {
            overrides::panel(ui, show, engine, st, actions)
        }),
    }
}

/// Draws the panes of the dock for `egui_dock`.
struct PaneViewer<'a> {
    show: &'a mut Show,
    engine: &'a mut Engine,
    st: &'a mut UiState,
    actions: &'a mut Vec<Action>,
}

impl egui_dock::TabViewer for PaneViewer<'_> {
    type Tab = Pane;

    fn id(&mut self, tab: &mut Pane) -> egui::Id {
        egui::Id::new(("newq_pane", *tab))
    }

    fn title(&mut self, tab: &mut Pane) -> egui::WidgetText {
        tab.title().into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Pane) {
        pane_ui(ui, *tab, self.show, self.engine, self.st, self.actions);
    }

    fn context_menu(&mut self, ui: &mut Ui, tab: &mut Pane, _path: egui_dock::NodePath) {
        if ui.button("Pop out to a window").clicked() {
            self.actions.push(Action::PopOut(*tab));
            ui.close();
        }
    }

    // Double-clicking a tab pops it out.
    fn on_tab_button(&mut self, tab: &mut Pane, response: &egui::Response) {
        if response.double_clicked() {
            self.actions.push(Action::PopOut(*tab));
        }
    }

    fn on_close(&mut self, tab: &mut Pane) -> egui_dock::tab_viewer::OnCloseResponse {
        if *tab == Pane::Settings {
            end_preview_edits(self.st);
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    // Panes only move within the dock or to a window of their own, never float
    // over each other.
    fn allowed_in_windows(&self, _tab: &mut Pane) -> bool {
        false
    }

    // Each pane scrolls itself where it needs to.
    fn scroll_bars(&self, _tab: &Pane) -> [bool; 2] {
        [false, false]
    }
}

/// The main window's panes: tiled so that making one bigger makes its
/// neighbours smaller and nothing overlaps, with tabs that can be dragged to
/// rearrange them.
fn dock_area(
    ui: &mut Ui,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    let mut style = egui_dock::Style::from_egui(ui.style());
    // How close a divider can get to the edge of the space: enough that no
    // pane is squeezed to nothing.
    style.separator.extra = 90.0;
    style.separator.width = 2.0;
    style.separator.extra_interact_width = 6.0;
    // The dock is moved out of the state while it is drawn: the panes borrow
    // the rest of it. (What the inspector needs of it is noted first.)
    st.timeline.pane_in_front = Some(st.layout.in_front(Pane::Timeline));
    let mut dock = std::mem::replace(&mut st.layout.dock, egui_dock::DockState::new(vec![]));
    egui_dock::DockArea::new(&mut dock)
        .id(egui::Id::new("newq_dock"))
        .style(style)
        .show_add_buttons(false)
        .show_add_popup(false)
        .show_leaf_close_all_buttons(false)
        .show_leaf_collapse_buttons(false)
        .show_inside(
            ui,
            &mut PaneViewer {
                show,
                engine,
                st,
                actions,
            },
        );
    st.layout.dock = dock;
    st.timeline.pane_in_front = None;
}

/// What a pane in a window of its own draws: the pane, under a bar that puts
/// it back. Hotkeys work here too.
pub fn draw_popout(
    ui: &mut Ui,
    pane: Pane,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
) {
    stage_lineup::tend(show, st);
    st.display_labels = display_labels(show);
    st.drawing_in = Some(pane);
    let mut actions: Vec<Action> = Vec::new();
    actions.append(&mut st.stage.actions);
    // A quit asked for here (Ctrl+Q) is asked about here too, as in the main
    // window; the answer is acted on there.
    leave::window(ui.ctx(), engine, st);
    inspector::window(ui.ctx(), show, st, &mut actions, Some(pane));
    keyboard(ui.ctx(), show, st, &mut actions);
    leave::keys_behind(st, &mut actions);
    egui::Panel::top("popout_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(pane.title()).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("Dock back")
                    .on_hover_text("Put it back in the main window")
                    .clicked()
                {
                    actions.push(Action::DockBack(pane));
                }
            });
        });
    });
    egui::CentralPanel::default().show(ui, |ui| {
        pane_ui(ui, pane, show, engine, st, &mut actions);
    });
    if std::mem::take(&mut st.want_new_preview) {
        actions.push(Action::NewPreview);
    }
    preview_edit::take_actions(st, &mut actions);
    preview_edit::end_frame(ui.ctx(), st);
    // A popped-out inspector's waveform: a press is a step of its own, a drag one step.
    let wave = wave_edit::take_undo(ui.ctx());
    if wave.pressed {
        st.history.end_burst();
    }
    if wave.dragging {
        st.wave_held = true;
    }
    let acted = !actions.is_empty();
    let mid_drag = preview_edit::before_actions(show, st, &actions, ui.ctx().input(|i| i.time));
    if acted {
        ui.ctx().request_repaint();
        if !mid_drag {
            st.history.end_burst();
        }
    }
    for a in actions {
        apply(a, show, engine, st);
    }
    // The main window is what notices that the show has changed (for the
    // unsaved mark and undo), so tell it to look.
    if acted || ui.ctx().input(editing_input) {
        st.json_stale = true;
    }
    st.drawing_in = None;
}

/// Closing the settings also puts away what was being edited on the preview,
/// which has no button of its own once the settings are gone.
fn close_settings(st: &mut UiState) {
    st.layout.close(Pane::Settings);
    end_preview_edits(st);
}

/// A corner pin or area being edited has no button of its own once the
/// settings are gone.
fn end_preview_edits(st: &mut UiState) {
    st.geometry_edit = None;
    st.area_edit = None;
    st.handle_sel.set(None);
}

fn transport(
    ui: &mut Ui,
    show: &Show,
    engine: &mut Engine,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        let go = egui::Button::new(
            RichText::new("GO")
                .size(theme::size::DISPLAY)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(GO_GREEN)
        .corner_radius(CornerRadius::same(theme::radius::LARGE))
        .min_size(Vec2::new(150.0, 76.0));
        let on_timeline = timeline::list_tab::active(show, engine).is_some();
        if ui
            .add(go)
            .on_hover_text(if on_timeline {
                "GO (0): run the timeline, or carry it on from a pause; Space plays and pauses it"
            } else {
                "GO (0, or Space on a cue list): fire the cue at the playhead"
            })
            .clicked()
        {
            actions.push(Action::Go);
        }
        ui.add_space(theme::space::L);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = theme::space::XS;
            // The cue GO will fire: disarmed cues at the playhead are passed over.
            let at_playhead = engine.playhead.and_then(|id| show.cue_index(id));
            let next = at_playhead
                .and_then(|i| show.go_from(i))
                .map(|i| &show.cues[i]);
            let standing = if show.lists.is_empty() {
                "Standing by".to_string()
            } else {
                format!("Standing by · {}", show.list_name(engine.active_list))
            };
            ui.label(theme::caption(standing));
            if let Some((what, then)) = go_readout(show, engine) {
                #[cfg(test)]
                ui.data_mut(|d| {
                    d.insert_temp(
                        egui::Id::new("transport_readout"),
                        (what.clone(), then.clone()),
                    )
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(what)
                            .size(theme::size::TITLE)
                            .color(PLAYHEAD),
                    )
                    .truncate(),
                );
                if let Some(then) = then {
                    ui.add(egui::Label::new(RichText::new(then).color(theme::TEXT)).truncate());
                }
                return;
            }
            match next {
                Some(c) => {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{}  {}", c.number, c.name))
                                .size(theme::size::TITLE)
                                .color(PLAYHEAD),
                        )
                        .truncate(),
                    );
                    if !c.notes.trim().is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(c.notes.trim()).color(theme::TEXT))
                                .truncate(),
                        );
                    }
                }
                None if at_playhead.is_some() => {
                    ui.label(RichText::new("Nothing armed").size(theme::size::TITLE).weak());
                }
                None => {
                    ui.label(RichText::new("End of cue list").size(theme::size::TITLE).weak());
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let stop = egui::Button::new(
                RichText::new("STOP ALL")
                    .size(theme::size::HEADING)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(STOP_RED)
            .corner_radius(CornerRadius::same(theme::radius::MEDIUM))
            .min_size(Vec2::new(124.0, theme::TRANSPORT_H + 8.0));
            if ui
                .add(stop)
                .on_hover_text("Fade out everything (Esc). Press twice to stop instantly.")
                .clicked()
            {
                actions.push(Action::Panic);
            }
            let mode = if st.show_mode {
                egui::Button::new(
                    RichText::new("Show mode")
                        .size(theme::size::BODY + 1.0)
                        .color(Color32::BLACK),
                )
                .fill(PLAYHEAD)
            } else {
                egui::Button::new(RichText::new("Edit mode").size(theme::size::BODY + 1.0))
            };
            if ui
                .add(
                    mode.corner_radius(CornerRadius::same(theme::radius::MEDIUM))
                        .min_size(Vec2::new(112.0, theme::TRANSPORT_H + 8.0)),
                )
                .on_hover_text(if st.show_mode {
                    "Show mode: the show can't be edited by accident. Click to leave it (asks first)."
                } else {
                    "Edit mode: everything is available. Click for show mode, where nothing can be edited."
                })
                .clicked()
            {
                actions.push(Action::ToggleShowMode);
            }
            let label = if engine.paused {
                "▶ Resume"
            } else {
                "⏸ Pause"
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(label).size(theme::size::BODY + 1.0))
                        .corner_radius(CornerRadius::same(theme::radius::MEDIUM))
                        .min_size(Vec2::new(104.0, theme::TRANSPORT_H + 8.0)),
                )
                .on_hover_text("Pause / resume everything (P)")
                .clicked()
            {
                actions.push(Action::TogglePause);
            }
            // The variant sets' choices in use, switched here.
            variants_ui::top_bar(ui, show, engine, st, actions);
        });
    });
}

/// One message of the status bar: a chip with a mark and a few words, the
/// whole of it on hover (and in the list a click opens).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusChip {
    pub level: theme::Level,
    pub icon: &'static str,
    pub short: String,
    pub full: String,
    /// Where the tests find it (`net_media::note`), if they look for it.
    pub note: Option<&'static str>,
    /// Always drawn, cut short if need be (the latest message).
    pub keep: bool,
}

impl StatusChip {
    pub fn new(
        level: theme::Level,
        icon: &'static str,
        short: impl Into<String>,
        full: impl Into<String>,
    ) -> StatusChip {
        StatusChip {
            level,
            icon,
            short: short.into(),
            full: full.into(),
            note: None,
            keep: false,
        }
    }

    pub fn kept(mut self) -> StatusChip {
        self.keep = true;
        self
    }

    pub fn noted(mut self, name: &'static str) -> StatusChip {
        self.note = Some(name);
        self
    }
}

/// The widest a chip is drawn (its words cut short with "…" past it).
const CHIP_MOST: f32 = 260.0;
/// What a chip that must be seen is given at least, when the bar is short of room.
const CHIP_FORCED: f32 = 160.0;

/// The status bar's messages: the problems and passing news first (most
/// serious first), then the steady facts (the show file, the sound, the
/// network, ffmpeg) that sit at its right.
fn status_chips(show: &Show, engine: &Engine, st: &UiState) -> (Vec<StatusChip>, Vec<StatusChip>) {
    use theme::Level;
    let mut news: Vec<StatusChip> = Vec::new();
    let mut facts: Vec<StatusChip> = Vec::new();
    // First, and always drawn: a master away from normal (the Overrides).
    news.extend(overrides::chip(show, engine));
    match &engine.ff {
        Some(_) => facts.push(StatusChip::new(
            Level::Good,
            "✔",
            "ffmpeg",
            "FFmpeg was found: video and sound files can be played.",
        )),
        None => news.push(StatusChip::new(
            Level::Error,
            "⚠",
            "ffmpeg not found",
            "FFmpeg was not found, so no video or sound file can be played. Put ffmpeg and \
             ffprobe next to NewQ, in a folder named ffmpeg/bin beside it, on your PATH, or set \
             NEWQ_FFMPEG_DIR.",
        )),
    }
    if st.on_battery {
        news.push(StatusChip::new(
            Level::Error,
            "🔋",
            "On battery",
            "On battery: closing the lid will stop the show. A laptop with its lid closed keeps \
             showing on an external display only while it is plugged in. On battery it goes to \
             sleep. Plug it in, or keep the lid open.",
        ));
    }
    if let Some((short, full)) = crate::adapters::status() {
        news.push(StatusChip::new(Level::Error, "⚠", short, full));
    }
    // The audition's own trouble, while its window may be closed: a chip of
    // its own, never mixed with the house's sound device.
    if let Some(why) = st.audition.trouble() {
        news.push(
            StatusChip::new(Level::Warning, "🎧", "Audition refused", why)
                .noted("audition_refused"),
        );
    }
    let basic: Vec<(String, bool)> = st
        .monitors
        .iter()
        .map(|m| (m.title().to_string(), m.basic_driver))
        .collect();
    if let Some((short, full)) = crate::adapters::basic_driver_status(&basic) {
        news.push(StatusChip::new(Level::Error, "⚠", short, full));
    }
    if let Some(c) = net_media::status(st) {
        news.push(c);
    }
    if let Some(c) = text_cue::font_chip(show) {
        news.push(c);
    }
    match engine.audio.summary() {
        Ok(text) => facts.push(StatusChip::new(
            Level::Info,
            "🔊",
            text.clone(),
            format!("Sound: {text}"),
        )),
        Err(e) => news.push(StatusChip::new(
            Level::Error,
            "🔇",
            "No sound",
            format!("No sound: {e}"),
        )),
    }
    // Effects that are too much for this computer.
    if let Some(d) = engine.audio.device_status(None)
        && d.load_permille > 600
    {
        news.push(StatusChip::new(
            Level::Error,
            "⚠",
            format!("Audio at {}%", d.load_permille / 10),
            format!(
                "Audio at {}% of its time. Mixing the sound is taking most of the time it has, \
                 and above about 90% it breaks up. Switch off reverb, echo or other effects, or \
                 play fewer cues at once.",
                d.load_permille / 10
            ),
        ));
    }
    let reads = engine.picture_reads();
    let late = crate::render::late_frames_permille();
    if reads > engine.picture_layers() && late > 200 {
        news.push(StatusChip::new(
            Level::Error,
            "⚠",
            format!("Graphics behind ({}% late)", late / 10),
            format!(
                "The graphics card is behind: {}% of frames are late. It can't draw the \
                 pictures and their effects in time. Lower the blur radius, use fewer effects \
                 at once, or use smaller pictures.",
                late / 10
            ),
        ));
    }
    // Cues playing to a display whose monitor is away: they carry on, to
    // nothing, until it is back.
    let mut away: Vec<&str> = engine
        .active
        .iter()
        .filter_map(|a| a.output())
        .filter(|o| st.dark_outputs.contains(o))
        .filter_map(|o| show.output(o).map(|o| o.name.as_str()))
        .collect();
    away.sort();
    away.dedup();
    if !away.is_empty() {
        news.push(StatusChip::new(
            Level::Error,
            "⚠",
            format!("{} not connected", away.join(", ")),
            format!(
                "Playing to {} (not connected). The monitor this display is assigned to isn't \
                 connected. What is playing carries on and appears when it is back, or choose \
                 another monitor for it.",
                away.join(", ")
            ),
        ));
    }
    // A takeover, on the computer that took control and on the old primary.
    if let Some((line, words)) = st.takeover_line() {
        news.push(StatusChip::new(Level::Warning, "⚠", line, words));
    }
    // Sound left with the primary this computer took control from.
    if let Some(line) = st.sound_after_takeover_line(show) {
        news.push(StatusChip::new(Level::Error, "🔇", line.clone(), line));
    }
    // The next cue set for a time of day, if there is one.
    let timed: Vec<_> = show
        .cues
        .iter()
        .filter(|c| c.armed)
        .filter_map(|c| c.clock.map(|t| (c.id, t)))
        .collect();
    if let Some((id, at, secs)) = clock::upcoming(&timed, clock::now())
        && let Some(c) = show.cue(id)
    {
        news.push(StatusChip::new(
            Level::Warning,
            "⏰",
            format!("{at} {} in {}", c.name, fmt_wait(secs)),
            format!(
                "The next cue set to fire at a time of day: {} at {at}, in {}.",
                c.name,
                fmt_wait(secs)
            ),
        ));
    }
    if let Some(note) = network::login_note(st, std::time::Instant::now()) {
        news.push(StatusChip::new(Level::Warning, "ℹ", note, note));
    }
    if let Some((t, msg)) = engine.messages.back()
        && t.elapsed().as_secs() < 30
        && msg != crate::autostart::SWITCHED_OFF
    {
        news.push(StatusChip::new(Level::Warning, "ℹ", msg.clone(), msg.clone()).kept());
    }
    if let Some(why) = &st.save_failed {
        news.push(
            StatusChip::new(
                Level::Error,
                "⚠",
                "Save failed",
                format!("The show was not saved: {why}"),
            )
            .kept(),
        );
    }
    if let Some((code, _)) = engine.incoming.last()
        && let Some(from) = engine.incoming.source()
    {
        let text = format!(
            "{} {} {}",
            from.label(),
            code.tc,
            code.rate.label_drop(code.drop)
        );
        facts.push(StatusChip::new(
            Level::Good,
            "⏱",
            text.clone(),
            format!("The timecode coming in, and where from: {text}"),
        ));
    }
    if st.keeping_awake {
        facts.push(StatusChip::new(
            Level::Info,
            "☀",
            "Awake",
            format!(
                "NewQ is keeping this computer and its displays awake while a display is \
                 showing. {} turns this off.",
                settings::POWER.path()
            ),
        ));
    }
    // The show network: with the facts while all is well, with the problems
    // (counted, always in reach) when a computer or the primary is lost.
    if let Some(c) = network::status(st) {
        if c.level == Level::Error {
            news.push(c);
        } else {
            facts.push(c);
        }
    }
    let (name, whole) = match &st.show_path {
        Some(p) => (
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            p.display().to_string(),
        ),
        None => (
            "Unsaved show".to_string(),
            "This show has not been saved yet".to_string(),
        ),
    };
    facts.push(StatusChip::new(
        if st.dirty {
            theme::Level::Warning
        } else {
            theme::Level::Info
        },
        if st.dirty { "●" } else { "🗋" },
        name,
        if st.dirty {
            format!("{whole}, with changes not saved yet")
        } else {
            whole
        },
    ));
    // The most serious first (a stable sort keeps their order otherwise).
    news.sort_by_key(|c| std::cmp::Reverse(c.level));
    (news, facts)
}

/// How wide `chip` is drawn.
fn chip_width(ui: &Ui, chip: &StatusChip) -> f32 {
    let g = theme::one_line(
        ui,
        format!("{} {}", chip.icon, chip.short),
        egui::FontId::proportional(theme::size::CAPTION + 1.0),
        Color32::WHITE,
        CHIP_MOST - 2.0 * theme::space::M,
    );
    g.size().x + 2.0 * theme::space::M
}

/// Draw one chip no wider than `most`; its response (hover for the whole message).
fn draw_chip(ui: &mut Ui, chip: &StatusChip, most: f32) -> egui::Response {
    let color = chip.level.color();
    let galley = theme::one_line(
        ui,
        format!("{} {}", chip.icon, chip.short),
        egui::FontId::proportional(theme::size::CAPTION + 1.0),
        color,
        (most.min(CHIP_MOST) - 2.0 * theme::space::M).max(12.0),
    );
    let size = Vec2::new(
        galley.size().x + 2.0 * theme::space::M,
        galley.size().y + theme::space::S,
    );
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = match chip.level {
        theme::Level::Info => theme::RAISED.gamma_multiply(0.6),
        _ => color.gamma_multiply(0.16),
    };
    let fill = if resp.hovered() {
        fill.gamma_multiply(1.6)
    } else {
        fill
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme::radius::SMALL), fill);
    ui.painter().galley(
        egui::pos2(
            rect.left() + theme::space::M,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    if let Some(name) = chip.note {
        net_media::note(ui, name, rect);
    }
    #[cfg(test)]
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(String, egui::Rect)>>(egui::Id::new("status_chips"))
            .push((chip.short.clone(), rect))
    });
    let full = chip.full.clone();
    resp.on_hover_ui(|ui| {
        ui.set_max_width(360.0);
        ui.label(full);
    })
}

/// The list of every message, opened by a click on a chip or the count.
fn chip_list(resp: &egui::Response, chips: &[StatusChip]) {
    egui::Popup::menu(resp).show(|ui| {
        ui.set_max_width(420.0);
        for c in chips {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(c.icon).color(c.level.color()));
                ui.add(egui::Label::new(RichText::new(&c.full).color(theme::TEXT)).wrap());
            });
            ui.add_space(theme::space::S);
        }
    });
}

/// The least a chip is drawn (narrower, it is only in the count's list).
const CHIP_LEAST: f32 = 48.0;

/// Which of the news chips (widths `widths`, gap included; `forced` must be
/// seen) are drawn in `room`, and each one's width: those that must be seen
/// first, each cut short so the ones after it keep their room; the others as
/// they fit. Whether every one was drawn.
fn plan_chips(widths: &[f32], forced: &[bool], room: f32) -> (Vec<Option<f32>>, bool) {
    let n = widths.len();
    // What each needs: a forced one at least what it can be cut to.
    let need = |k: usize| {
        if forced[k] {
            widths[k].min(CHIP_FORCED)
        } else {
            widths[k]
        }
    };
    let mut free = room - (0..n).filter(|k| forced[*k]).map(need).sum::<f32>();
    let wanted: Vec<bool> = (0..n)
        .map(|k| {
            if forced[k] {
                true
            } else if widths[k] <= free {
                free -= widths[k];
                true
            } else {
                false
            }
        })
        .collect();
    let mut left = room;
    let mut out = vec![None; n];
    for k in 0..n {
        if !wanted[k] {
            continue;
        }
        let later: Vec<usize> = (k + 1..n).filter(|j| wanted[*j]).collect();
        let later_need: f32 = later.iter().map(|j| need(*j)).sum();
        let fair = left / (later.len() + 1) as f32;
        let most = if forced[k] {
            widths[k].min((left - later_need).max(fair))
        } else {
            widths[k].min(left)
        };
        if most < CHIP_LEAST {
            continue;
        }
        left -= most;
        out[k] = Some(most);
    }
    let all = out.iter().all(Option::is_some);
    (out, all)
}

fn status_bar(ui: &mut Ui, show: &Show, engine: &Engine, st: &UiState) {
    #[cfg(test)]
    ui.data_mut(|d| d.remove::<Vec<(String, egui::Rect)>>(egui::Id::new("status_chips")));
    let (news, facts) = status_chips(show, engine, st);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::space::S + 2.0;
        if st.show_mode {
            draw_chip(
                ui,
                &StatusChip::new(
                    theme::Level::Warning,
                    "🔒",
                    "Show mode",
                    "Show mode: edits are refused. Edit ▸ Edit mode (Ctrl+Shift+L).",
                ),
                CHIP_MOST,
            );
        }
        let gap = ui.spacing().item_spacing.x;
        let mut room = ui.available_width();
        // The facts at the right in a share of it (less with news to show):
        // the show file always, cut short when there is news; the rest are in
        // the count's list.
        let share = if news.is_empty() { 0.55 } else { 0.3 };
        let mut fact_w = 0.0;
        let mut shown_facts: Vec<(&StatusChip, f32)> = Vec::new();
        let mut dropped: Vec<StatusChip> = Vec::new();
        for f in facts.iter().rev() {
            let w = chip_width(ui, f) + gap;
            if shown_facts.is_empty() {
                let most = if news.is_empty() {
                    w
                } else {
                    w.min((room * share).max(CHIP_LEAST + gap))
                };
                fact_w += most;
                shown_facts.push((f, most));
            } else if fact_w + w < room * share {
                fact_w += w;
                shown_facts.push((f, w));
            } else {
                dropped.push(f.clone());
            }
        }
        room -= fact_w;
        // The news: the most serious, the latest message, and one the tests
        // look for must be seen; the others as they fit.
        let widths: Vec<f32> = news.iter().map(|c| chip_width(ui, c) + gap).collect();
        let forced: Vec<bool> = news
            .iter()
            .enumerate()
            .map(|(k, c)| k == 0 || c.keep || c.note.is_some())
            .collect();
        let listed: Vec<StatusChip> = news.iter().cloned().chain(dropped.clone()).collect();
        let worst = listed
            .iter()
            .map(|c| c.level)
            .max()
            .unwrap_or(theme::Level::Info);
        let count = StatusChip::new(
            worst,
            worst.mark(),
            format!("{}", listed.len()),
            format!(
                "{} messages, the most serious first. Click for all of them.",
                listed.len()
            ),
        );
        let count_w = chip_width(ui, &count) + gap;
        // The count is drawn whenever something isn't (or there are several).
        let mut plan = plan_chips(&widths, &forced, room);
        let with_count = listed.len() > 1 || !dropped.is_empty() || !plan.1;
        if with_count {
            plan = plan_chips(&widths, &forced, room - count_w);
            let r = draw_chip(ui, &count, CHIP_MOST);
            chip_list(&r, &listed);
        }
        for (k, c) in news.iter().enumerate() {
            if let Some(most) = plan.0[k] {
                let r = draw_chip(ui, c, most - gap);
                chip_list(&r, &news[k..k + 1]);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (f, most) in shown_facts {
                let r = draw_chip(ui, f, most - gap);
                chip_list(&r, std::slice::from_ref(f));
            }
        });
    });
}

/// The display a cue's picture is on, and how many more it is on too:
/// "Display 1 +2".
fn outputs_text(show: &Show, m: &MediaCue) -> String {
    let home = m
        .output
        .and_then(|o| show.output(o))
        .map_or("no display", |o| o.name.as_str());
    let more = m
        .also_on
        .iter()
        .filter(|o| Some(**o) != m.output && show.output(**o).is_some())
        .count();
    if more == 0 {
        home.to_string()
    } else {
        format!("{home} +{more}")
    }
}

pub(crate) fn cue_target_text(show: &Show, c: &Cue) -> String {
    match &c.kind {
        CueKind::Shader(s) => shader_cue::target_text(s, &outputs_text(show, &s.media)),
        CueKind::LiveAudio(a) => {
            let input = a
                .device
                .clone()
                .unwrap_or_else(|| "system default input".into());
            format!(
                "{input}  »  channels {}–{}",
                a.input_channel + 1,
                a.input_channel + 2
            )
        }
        CueKind::Video(m) | CueKind::Image(m) => {
            let file = m
                .file
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| "(no file)".into());
            let out = outputs_text(show, m);
            if m.layer == 0 {
                format!("{file}  »  {out}")
            } else {
                format!("{file}  »  {out}  (layer {})", m.layer)
            }
        }
        CueKind::Audio(m) => m
            .file
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| "(no file)".into()),
        CueKind::Fade(f) if f.bus.is_some() => f
            .bus
            .and_then(|b| show.bus(b))
            .map(|b| format!("» bus {}", b.name))
            .unwrap_or_else(|| "(no bus)".into()),
        CueKind::Fade(f) => f
            .target
            .and_then(|t| show.cue(t))
            .map(|t| format!("» {}", cue_label(t)))
            .unwrap_or_else(|| "(no target)".into()),
        CueKind::Stop(s) => s
            .target
            .and_then(|t| show.cue(t))
            .map(|t| format!("» {}", cue_label(t)))
            .unwrap_or_else(|| "» everything".into()),
        CueKind::Wait(_) => String::new(),
        CueKind::Screen(s) => screen_cue::target_text(show, s),
        CueKind::Unknown(_) => c.kind.unknown_note().unwrap_or_default(),
        CueKind::Timecode(t) => format!(
            "{} from {} ({})",
            t.port.as_deref().unwrap_or("(no output)"),
            t.start,
            t.rate.label()
        ),
        CueKind::Control(ctl) => timeline::describe_control(show, c, ctl),
        CueKind::Send(s) => crate::output::describe(s),
        CueKind::Text(t) => {
            let first = match t.source {
                crate::show::TextSource::Static => t.text.lines().next().unwrap_or("").trim(),
                crate::show::TextSource::Clock { .. } => "clock",
                crate::show::TextSource::Timer { up: false, .. } => "countdown",
                crate::show::TextSource::Timer { up: true, .. } => "count up",
            };
            let more = if t.text.lines().nth(1).is_some() {
                " …"
            } else {
                ""
            };
            let out = outputs_text(show, &t.media);
            format!("“{first}{more}”  »  {out}")
        }
        CueKind::Shape(s) => {
            let out = outputs_text(show, &s.media);
            let layer = if s.media.layer == 0 {
                String::new()
            } else {
                format!("  (layer {})", s.media.layer)
            };
            let [r, g, b, _] = s.color;
            format!(
                "{}  #{r:02X}{g:02X}{b:02X}  »  {out}{layer}",
                s.shape.label()
            )
        }
        CueKind::Camera(cam) => {
            let device = if cam.device.is_empty() {
                "(no camera)".to_string()
            } else {
                device_label(&cam.device)
            };
            let out = outputs_text(show, &cam.media);
            format!("{device}  »  {out}")
        }
        CueKind::Group(g) if g.slides.is_some() => {
            let n = show
                .children(c.id)
                .iter()
                .filter(|c| matches!(c.kind, CueKind::Image(_)))
                .count();
            let plural = if n == 1 { "" } else { "s" };
            if g.slides.is_some_and(|s| s.advance == Advance::OnGo) {
                format!("{n} slide{plural} · on GO")
            } else {
                format!("{n} slide{plural} · {}", fmt_time(show.slides_length(c.id)))
            }
        }
        CueKind::Group(g) => {
            // The mode first: the column is narrow.
            let n = show.children(c.id).len();
            format!(
                "{} · {n} cue{}",
                group_mode_words(g),
                if n == 1 { "" } else { "s" }
            )
        }
    }
}

/// Whether the cue list's Continue column shows `c`'s continue: one that is
/// followed (a top-level cue's, not a "start first and enter" group's; a
/// child's only inside such a group).
fn continue_shown(show: &Show, c: &Cue) -> bool {
    match show.cue_index(c.id) {
        Some(i) if show.is_enter_group(i) => false,
        Some(i) if c.parent.is_some() => show.entered_group(i).is_some(),
        _ => c.parent.is_none(),
    }
}

/// Whether the cue list marks `c`'s row as the playhead's: it is there, or
/// `c` is a collapsed group with the playhead on one of its hidden children
/// (a "start first and enter" group GO went into).
fn marks_playhead(show: &Show, playhead: Option<CueId>, c: &Cue) -> bool {
    playhead == Some(c.id)
        || matches!(&c.kind, CueKind::Group(g) if g.collapsed)
            && playhead
                .and_then(|p| show.cue(p))
                .is_some_and(|p| p.parent == Some(c.id))
}

/// A group's mode in a word or two, with its ticks: "in order, shuffle,
/// loop", "random, no repeats" (the cue list's target column is narrow; the
/// inspector has the whole name).
fn group_mode_words(g: &crate::show::GroupCue) -> String {
    let mut words = match g.mode {
        GroupMode::Timeline => "all together",
        GroupMode::Playlist => "in order",
        GroupMode::Enter => "enter",
        GroupMode::Random => "random",
        GroupMode::Other(_) => "a newer NewQ's mode",
    }
    .to_string();
    for (on, word) in [
        (g.shuffles(), "shuffle"),
        (g.loops(), "loop"),
        (g.mode == GroupMode::Random && g.no_repeat, "no repeats"),
    ] {
        if on {
            words.push_str(", ");
            words.push_str(word);
        }
    }
    words
}

/// A group's line in the cue list: `cue_target_text`; for one that picks at
/// random or shuffles, the child it plays next first, where the narrow column
/// shows it ("random · next 2.2").
fn group_target_text(show: &Show, engine: &Engine, c: &Cue) -> String {
    match &c.kind {
        CueKind::Group(g) if g.draws() => {
            match engine.group_next(show, c.id).and_then(|id| show.cue(id)) {
                Some(next) => {
                    // The mode first (a shuffled playlist without "in order"),
                    // then the next child's number alone, so the narrow
                    // column shows both; the inspector has the rest.
                    let words = match g.mode {
                        GroupMode::Random => "random".to_string(),
                        _ => group_mode_words(g).replace("in order, ", ""),
                    };
                    format!("{words} · next {}", next.number)
                }
                None => cue_target_text(show, c),
            }
        }
        _ => cue_target_text(show, c),
    }
}

/// The tabs of the cue lists. Right-click one to rename it, GO on it or remove it.
fn cue_list_tabs(
    ui: &mut Ui,
    show: &Show,
    engine: &Engine,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        for (n, id) in show.list_ids().into_iter().enumerate() {
            let name = show.list_name(id);
            let here = engine.active_list == id;
            let is_timeline = timeline::list_tab::is_timeline_list(show, id);
            let resp = if is_timeline {
                ui.selectable_label(here, format!("🎞 {name}"))
                    .on_hover_text("A timeline: its cues are clips on one clock")
            } else {
                ui.selectable_label(here, &name)
            };
            #[cfg(test)]
            ui.data_mut(|d| {
                d.get_temp_mut_or_default::<Vec<(u32, egui::Rect)>>(egui::Id::new("list_tabs"))
                    .push((id, resp.rect))
            });
            if resp.clicked() && !here {
                actions.push(Action::SelectList(id));
            }
            resp.context_menu(|ui| {
                let mut edited = name.clone();
                if ui
                    .add_enabled(
                        !st.show_mode,
                        egui::TextEdit::singleline(&mut edited).desired_width(140.0),
                    )
                    .changed()
                {
                    actions.push(Action::RenameList(id, edited));
                }
                if ui.button("▶ GO on this list").clicked() {
                    actions.push(Action::GoList(n as u32 + 1));
                    ui.close();
                }
                // The main list is never a timeline; another can become one
                // (if it holds no groups) and go back.
                if id != 0 {
                    let (label, hover) = if is_timeline {
                        (
                            "Make it a plain cue list",
                            "Its cues stay, with their pre-waits; GO fires them one by one again",
                        )
                    } else {
                        (
                            "Make this list a timeline",
                            "Its cues become clips on one clock, each starting at its pre-wait; \
                             GO runs it. A list with groups in it can't be one.",
                        )
                    };
                    let r = ui
                        .add_enabled(!st.show_mode, egui::Button::new(label))
                        .on_hover_text(hover);
                    #[cfg(test)]
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("list_tab_convert"), r.rect));
                    if r.clicked() {
                        actions.push(Action::Timeline(
                            timeline::TimelineAction::SetListTimeline {
                                list: id,
                                on: !is_timeline,
                            },
                        ));
                        ui.close();
                    }
                }
                if id != 0
                    && ui
                        .add_enabled(!st.show_mode, egui::Button::new("Delete list and its cues"))
                        .clicked()
                {
                    actions.push(Action::RemoveList(id));
                    ui.close();
                }
            });
        }
        ui.add_enabled_ui(!st.show_mode, |ui| {
            let r = ui
                .menu_button("+", |ui| {
                    if ui.button("New cue list").clicked() {
                        actions.push(Action::AddList);
                        ui.close();
                    }
                    let r = ui
                        .button("🎞 New timeline")
                        .on_hover_text("A list whose cues are clips on tracks, on one clock");
                    #[cfg(test)]
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("list_tab_new_timeline"), r.rect));
                    if r.clicked() {
                        actions.push(Action::Timeline(timeline::TimelineAction::NewTimelineList));
                        ui.close();
                    }
                })
                .response
                .on_hover_text("New cue list or timeline");
            #[cfg(test)]
            ui.data_mut(|d| d.insert_temp(egui::Id::new("list_tab_plus"), r.rect));
            #[cfg(not(test))]
            let _ = r;
        });
    });
}

/// The room a played mark's tick takes at the end of the number's column.
const PLAYED_TICK_W: f32 = 12.0;
/// The room a flag takes at the end of the name's column.
const FLAG_W: f32 = 16.0;

/// The played mark: a small tick ending just before `right`, centred on `y`.
fn played_tick(painter: &egui::Painter, right: f32, y: f32) {
    let x = right - PLAYED_TICK_W + 1.0;
    painter.line(
        vec![
            egui::pos2(x, y),
            egui::pos2(x + 3.0, y + 3.0),
            egui::pos2(x + 9.0, y - 3.5),
        ],
        Stroke::new(1.5, theme::TEXT_WEAK),
    );
}

/// The flag of a flagged cue, in the `FLAG_W` from `x`, centred on `y`: a
/// pole and a pennant (drawn, so no font has to have the sign).
fn flag_mark(painter: &egui::Painter, x: f32, y: f32) {
    let pole = x + 4.0;
    painter.vline(
        pole,
        (y - 7.0)..=(y + 7.0),
        Stroke::new(1.5, theme::WARNING),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(pole, y - 7.0),
            egui::pos2(pole + 10.0, y - 3.5),
            egui::pos2(pole, y),
        ],
        theme::WARNING,
        Stroke::NONE,
    ));
}

/// Whether Find's box asks for the flagged cues alone.
fn flagged_filter(filter: &str) -> bool {
    filter
        .trim()
        .eq_ignore_ascii_case(crate::show::FLAGGED_WORD)
}

fn cue_list(
    ui: &mut Ui,
    show: &Show,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    if show.cues.is_empty() && show.lists.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new(
                    "No cues yet.\n\nDrag video, image or audio files here,\nor use the Cue menu.",
                )
                .size(18.0)
                .weak(),
            );
        });
        return;
    }
    if !show.lists.is_empty() {
        #[cfg(test)]
        ui.data_mut(|d| d.remove::<Vec<(u32, egui::Rect)>>(egui::Id::new("list_tabs")));
        cue_list_tabs(ui, show, engine, st, actions);
    }
    // A timeline list: its tracks in place of the rows (unless its rows are asked for).
    if timeline::list_tab::draw(ui, show, engine, st, actions) {
        return;
    }
    // The search box: only the cues that match show.
    let flag_button = show.cues.iter().any(|c| c.flagged) || flagged_filter(&st.cue_filter);
    let find_reserve = if flag_button { 150.0 } else { 70.0 };
    ui.horizontal(|ui| {
        ui.label(RichText::new("Find").weak());
        let find = ui.add(
            egui::TextEdit::singleline(&mut st.cue_filter)
                .id(egui::Id::new("cue_find"))
                .hint_text("number, name, notes, type or file")
                .desired_width((ui.available_width() - find_reserve).max(80.0)),
        );
        if st.find_focus {
            st.find_focus = false;
            find.request_focus();
        }
        st.finding = find.has_focus();
        if find.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            st.cue_filter.clear();
            find.surrender_focus();
            st.finding = false;
        }
        if !st.cue_filter.is_empty() && ui.small_button("Clear").clicked() {
            st.cue_filter.clear();
        }
        // The flagged cues alone (Find's word for them), and back.
        if flag_button {
            let on = flagged_filter(&st.cue_filter);
            // A toggle: framed, and filled while on.
            let mut b = egui::Button::new(RichText::new("Flagged").color(if on {
                theme::TEXT_STRONG
            } else {
                theme::TEXT
            }))
            .selected(on);
            if on {
                b = b.fill(theme::ACCENT_FILL);
            }
            let r = ui
                .add(b)
                .on_hover_text("Show only the flagged cues (Ctrl+G steps to the next one)");
            #[cfg(test)]
            ui.data_mut(|d| d.insert_temp(egui::Id::new("find_flagged"), r.rect));
            if r.clicked() {
                st.cue_filter = if on {
                    String::new()
                } else {
                    crate::show::FLAGGED_WORD.to_string()
                };
            }
        }
        let n = st.selection(show).len();
        if n > 1 {
            ui.label(RichText::new(format!("{n} cues selected")).weak());
        }
    });
    let total = ui.available_width();
    let cols = list_columns(total, !st.prefs.hide_cue_media);
    let col_x = |i: usize, left: f32| left + cols[..i].iter().map(|c| c.1).sum::<f32>();
    #[cfg(test)]
    {
        let left = ui.max_rect().left();
        let spans: Vec<(f32, f32)> = (0..cols.len())
            .map(|i| (col_x(i, left), col_x(i, left) + cols[i].1))
            .collect();
        ui.data_mut(|d| d.insert_temp(egui::Id::new("cue_cols"), spans));
    }

    let (header, _) = ui.allocate_exact_size(Vec2::new(total, 20.0), Sense::hover());
    let painter = ui.painter();
    for (i, (title, w)) in cols.iter().enumerate() {
        if title.is_empty() {
            continue;
        }
        let galley = theme::one_line(
            ui,
            (*title).into(),
            egui::FontId::proportional(theme::size::CAPTION),
            theme::TEXT_WEAK,
            w - 8.0,
        );
        painter.galley(
            egui::pos2(
                col_x(i, header.left()) + 4.0,
                header.center().y - galley.size().y / 2.0,
            ),
            galley,
            theme::TEXT_WEAK,
        );
    }
    ui.separator();
    st.cue_media.poll();
    // New pictures are made only out of Show mode with the previews on, and
    // made and uploaded only when the governor lets the previews draw (they
    // give way to the displays).
    let media_shown = !st.prefs.hide_cue_media;
    let may_start = media_shown && !st.show_mode && !st.prefs.previews_off;
    let mut budget: Option<cue_media::Budget> = None;
    let mut media_waiting = false;
    let mut media_held = false;
    if !may_start {
        st.cue_media.hold();
    }

    // Only the rows in view are laid out and drawn: a show of thousands of cues
    // costs no more per frame than one of a few dozen.
    let query = st.cue_filter.trim().to_lowercase();
    let mut visible = if query.is_empty() {
        show.visible_indices()
    } else {
        show.matching_indices(&query)
    };
    visible.retain(|&i| show.cues[i].list == engine.active_list);
    if !query.is_empty() && visible.is_empty() {
        ui.label(RichText::new("No cue matches.").weak());
    } else if visible.is_empty() {
        ui.label(
            RichText::new("This list has no cues yet. Use the Cue menu, or drag files here.")
                .weak(),
        );
    }
    ui.spacing_mut().item_spacing.y = 1.0;
    let row_pitch = ROW_H + ui.spacing().item_spacing.y;
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("cue_rows"), Vec::<(CueId, egui::Rect)>::new()));
    #[cfg(test)]
    ui.data_mut(|d| {
        d.insert_temp(
            egui::Id::new("cue_marks"),
            Vec::<(CueId, bool, bool)>::new(),
        )
    });
    // The cues picked, and whether rows can be dragged (not in show mode, and
    // not while a search hides most of the list).
    let picked = st.selection(show);
    let picked_set: std::collections::HashSet<CueId> = picked.iter().copied().collect();
    let can_drag = !st.show_mode && query.is_empty();
    let dragged = egui::DragAndDrop::payload::<DraggedCues>(ui.ctx());
    let drag_set: std::collections::HashSet<CueId> = dragged
        .as_ref()
        .map(|d| d.0.iter().copied().collect())
        .unwrap_or_default();
    let carries_group = !drag_set.is_empty()
        && show
            .cues
            .iter()
            .any(|c| matches!(c.kind, CueKind::Group(_)) && drag_set.contains(&c.id));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, ROW_H, visible.len(), |ui, rows| {
            // Dragging near the top or bottom edge scrolls the list.
            if dragged.is_some() {
                if let Some(pos) = ui.ctx().pointer_latest_pos() {
                    let view = ui.clip_rect();
                    if view.x_range().contains(pos.x) {
                        if pos.y < view.top() + 28.0 {
                            ui.scroll_with_delta(Vec2::new(0.0, 14.0));
                        } else if pos.y > view.bottom() - 28.0 {
                            ui.scroll_with_delta(Vec2::new(0.0, -14.0));
                        }
                    }
                }
                ui.ctx().request_repaint();
            }
            if st.scroll_to_selected {
                st.scroll_to_selected = false;
                // The row may not be drawn, so find where it would be.
                if let Some(r) = visible
                    .iter()
                    .position(|&i| Some(show.cues[i].id) == st.selected)
                {
                    let top = ui.max_rect().top() - rows.start as f32 * row_pitch;
                    let at = egui::pos2(ui.max_rect().left(), top + r as f32 * row_pitch);
                    ui.scroll_to_rect(egui::Rect::from_min_size(at, Vec2::new(total, ROW_H)), None);
                }
            }
            let show_mode = st.show_mode;
            let groups: Vec<(CueId, String)> = show
                .cues
                .iter()
                .filter(|c| matches!(c.kind, CueKind::Group(_)) && c.list == engine.active_list)
                .map(|c| (c.id, cue_label(c)))
                .collect();
            let lists: Vec<(u32, String)> = show
                .list_ids()
                .into_iter()
                .map(|l| (l, show.list_name(l)))
                .collect();
            for &idx in &visible[rows] {
                let c = &show.cues[idx];
                let sense = if can_drag {
                    Sense::click_and_drag()
                } else {
                    Sense::click()
                };
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(total, ROW_H), sense);
                #[cfg(test)]
                ui.data_mut(|d| {
                    d.get_temp_mut_or_default::<Vec<(CueId, egui::Rect)>>(egui::Id::new("cue_rows"))
                        .push((c.id, rect))
                });
                // The fold arrow of a group sits at the start of its name.
                let indent = if c.parent.is_some() {
                    CHILD_INDENT
                } else {
                    0.0
                };
                let fold = match &c.kind {
                    CueKind::Group(g) => {
                        let x = col_x(COL_NAME, rect.left()) + 2.0;
                        let arrow = egui::Rect::from_min_size(
                            egui::pos2(x, rect.top()),
                            Vec2::new(FOLD_W, ROW_H),
                        );
                        let r = ui.interact(arrow, resp.id.with("fold"), Sense::click());
                        if r.clicked() {
                            actions.push(Action::ToggleGroup(c.id));
                        }
                        Some(g.collapsed)
                    }
                    _ => None,
                };
                if resp.clicked() {
                    // Ctrl (Cmd on a Mac) adds or removes a cue; Shift takes a run of them.
                    let m = ui.input(|i| i.modifiers);
                    actions.push(if m.command {
                        Action::ToggleSelect(c.id)
                    } else if m.shift {
                        Action::SelectRange(c.id)
                    } else {
                        Action::Select(c.id)
                    });
                }
                if resp.double_clicked() {
                    // A timeline group opens in the tracks editor (GO or the
                    // menu's Fire start it); any other cue fires.
                    let tl = crate::timeline::TimelineKey::Group(c.id);
                    actions.push(if crate::timeline::model::is_timeline(show, tl) {
                        Action::Timeline(timeline::TimelineAction::Open(Some(tl)))
                    } else {
                        Action::FireSelected
                    });
                }
                if can_drag && resp.drag_started() {
                    // Dragging a cue of the selection takes all of it; any other cue alone.
                    let ids = if picked_set.contains(&c.id) {
                        picked.clone()
                    } else {
                        actions.push(Action::Select(c.id));
                        vec![c.id]
                    };
                    resp.dnd_set_drag_payload(DraggedCues(ids));
                }
                if let Some(d) = &dragged {
                    // Where a drop here would go: into a group (its middle), before
                    // this cue (its top half) or after it (the rest).
                    let own =
                        drag_set.contains(&c.id) || c.parent.is_some_and(|g| drag_set.contains(&g));
                    if !own
                        && let Some(pos) = ui.ctx().pointer_latest_pos()
                        && rect.contains(pos)
                    {
                        let frac = (pos.y - rect.top()) / ROW_H;
                        let is_group = matches!(c.kind, CueKind::Group(_));
                        let open_group_child = match &c.kind {
                            CueKind::Group(g) if !g.collapsed && !carries_group => show
                                .children(c.id)
                                .iter()
                                .find(|k| !drag_set.contains(&k.id))
                                .map(|k| k.id),
                            _ => None,
                        };
                        let (at, line) = if is_group && !carries_group && (0.3..0.7).contains(&frac)
                        {
                            (DropAt::Into(c.id), None)
                        } else if frac < 0.5 {
                            (DropAt::Before(c.id), Some(rect.top()))
                        } else if let Some(first) = open_group_child {
                            (DropAt::Before(first), Some(rect.bottom()))
                        } else {
                            (DropAt::After(c.id), Some(rect.bottom()))
                        };
                        let color = ui.visuals().selection.stroke.color;
                        match line {
                            Some(y) => {
                                ui.painter().hline(
                                    rect.left()..=rect.right(),
                                    y,
                                    Stroke::new(2.0, color),
                                );
                            }
                            None => {
                                ui.painter().rect_stroke(
                                    rect.shrink(1.0),
                                    2.0,
                                    Stroke::new(2.0, color),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                        if ui.input(|i| i.pointer.any_released()) {
                            actions.push(Action::MoveCues(d.0.clone(), at));
                        }
                    }
                }
                resp.context_menu(|ui| {
                    cue_context_menu(ui, c, &groups, &lists, show_mode, &picked, actions)
                });
                let status = engine.status(c.id);
                let selected = picked_set.contains(&c.id);
                let at_playhead = marks_playhead(show, engine.playhead, c);
                let painter = ui.painter_at(rect);
                let v = ui.visuals();
                let bg = if selected {
                    v.selection.bg_fill
                } else if resp.hovered() {
                    v.widgets.hovered.weak_bg_fill
                } else {
                    v.faint_bg_color
                };
                painter.rect_filled(rect, 2.0, bg);
                // A colour label: a faint wash over the row and a stripe at its edge.
                if let Some(label) = c.color {
                    let [r, g, b] = label.rgb();
                    let tint = Color32::from_rgb(r, g, b);
                    painter.rect_filled(rect, 2.0, tint.gamma_multiply(0.14));
                    painter.rect_filled(
                        egui::Rect::from_min_size(rect.min, Vec2::new(4.0, ROW_H)),
                        2.0,
                        tint,
                    );
                }
                // The row is its cue's progress bar: elapsed against its
                // length, a pre-wait counting down, or (no end) a gentle pulse.
                let now = ui.input(|i| i.time);
                match row_progress(&status, now) {
                    RowProgress::Idle => {}
                    RowProgress::Part { frac, waiting } => {
                        let color = if waiting { PREWAIT } else { PLAYING };
                        let mut r = rect;
                        r.set_width(rect.width() * frac);
                        painter.rect_filled(r, 2.0, color.gamma_multiply(0.6));
                        // Its leading edge, a little brighter.
                        if frac < 1.0 {
                            painter.vline(
                                r.right(),
                                r.y_range(),
                                Stroke::new(2.0, color.gamma_multiply(1.4)),
                            );
                        }
                    }
                    RowProgress::Open { glow } => {
                        painter.rect_filled(rect, 2.0, PLAYING.gamma_multiply(glow));
                    }
                }
                if at_playhead {
                    painter.rect_stroke(
                        rect.shrink(1.0),
                        2.0,
                        Stroke::new(2.0, PLAYHEAD),
                        egui::StrokeKind::Inside,
                    );
                }
                // A disarmed cue, or one in a disarmed group, is greyed out.
                let live = show.is_armed(idx);
                let text_color = if live {
                    v.strong_text_color()
                } else {
                    v.weak_text_color()
                };
                let font = egui::FontId::proportional(theme::size::BODY);
                let y = rect.center().y;
                let (marker, marker_color) = match status {
                    CueStatus::Playing { .. } => ("▶", theme::GO),
                    CueStatus::PreWait { .. } => ("…", PLAYHEAD),
                    CueStatus::Idle if at_playhead => ("➡", PLAYHEAD),
                    CueStatus::Idle => ("", PLAYHEAD),
                };
                // Played this session (`Engine::has_played`): its number
                // dimmed, a small tick at the end of the number's column.
                // Flagged: a flag at the end of the name's. Each keeps its
                // room from the text.
                let has_played = engine.has_played(c.id);
                let mark_room = |i: usize| match i {
                    COL_NUMBER if has_played => PLAYED_TICK_W,
                    COL_NAME if c.flagged => FLAG_W,
                    _ => 0.0,
                };
                #[cfg(test)]
                ui.data_mut(|d| {
                    d.get_temp_mut_or_default::<Vec<(CueId, bool, bool)>>(egui::Id::new(
                        "cue_marks",
                    ))
                    .push((c.id, has_played, c.flagged))
                });
                // The text cut short with "…" where it doesn't fit, and the
                // whole of it on hover.
                let pointer = resp.hover_pos();
                let mut whole: Option<String> = None;
                let mut cell_dx = |i: usize, dx: f32, text: String, color: Color32| {
                    let x0 = col_x(i, rect.left());
                    // A child's indent doesn't take from its number's room
                    // (it runs on into the icon's column, whose own indent
                    // keeps clear of it), and the icon is never cut.
                    // The icon is never cut (it fits its column).
                    let room = match i {
                        COL_ICON => 200.0,
                        _ => cols[i].1 - 8.0 - dx - mark_room(i),
                    };
                    if text.is_empty() || room <= 0.0 {
                        return;
                    }
                    let galley = theme::one_line(ui, text.clone(), font.clone(), color, room);
                    let at = egui::pos2(x0 + 4.0 + dx, y - galley.size().y / 2.0);
                    if galley.elided && pointer.is_some_and(|p| (x0..x0 + cols[i].1).contains(&p.x))
                    {
                        whole = Some(text);
                    }
                    painter.galley(at, galley, color);
                };
                cell_dx(COL_MARK, 0.0, marker.into(), marker_color);
                if marker.is_empty() && engine.is_prepared(c.id) {
                    painter.circle_filled(egui::pos2(rect.left() + 12.0, y), 3.5, GO_GREEN);
                } else if marker.is_empty() && !live {
                    painter.circle_stroke(
                        egui::pos2(rect.left() + 12.0, y),
                        3.5,
                        Stroke::new(1.0, v.weak_text_color()),
                    );
                }
                let number_color = if has_played && live {
                    theme::TEXT_WEAK
                } else {
                    text_color
                };
                cell_dx(COL_NUMBER, indent, c.number.clone(), number_color);
                if has_played {
                    played_tick(&painter, col_x(COL_ICON, rect.left()), y);
                }
                if c.flagged {
                    flag_mark(&painter, col_x(COL_TARGET, rect.left()) - FLAG_W, y);
                }
                // A child's indent is its number's; the icon stays in its column.
                cell_dx(COL_ICON, 0.0, c.kind.cue_type().icon().into(), text_color);
                // Its picture or the shape of its sound.
                if media_shown {
                    let ctx = ui.ctx().clone();
                    let now_budget = match budget {
                        Some(b) => b,
                        None => {
                            let b = cue_media::Budget::of(st.preview_budget(
                                crate::preview_pace::PreviewId::Other("cue pictures", 0),
                            ));
                            // Paused: what waits is let go, asked for again after.
                            if b == cue_media::Budget::Paused {
                                st.cue_media.hold();
                            }
                            budget = Some(b);
                            b
                        }
                    };
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(col_x(COL_MEDIA, rect.left()) + 2.0, rect.top() + 3.0),
                        Vec2::new(cols[COL_MEDIA].1 - 6.0, ROW_H - 6.0),
                    );
                    // (The picture of the variant choice in use.)
                    let shown = engine.played(show, c);
                    match st
                        .cue_media
                        .look(&ctx, engine.ff.as_ref(), &shown, may_start, now_budget)
                    {
                        cue_media::Look::Picture(tex) => {
                            let size = tex.size_vec2();
                            let scale = (cell.width() / size.x).min(cell.height() / size.y);
                            let r = egui::Rect::from_center_size(cell.center(), size * scale);
                            painter.rect_filled(r, 2.0, theme::INSET);
                            painter.image(
                                tex.id(),
                                r,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                if live {
                                    Color32::WHITE
                                } else {
                                    Color32::from_gray(110)
                                },
                            );
                        }
                        cue_media::Look::Wave(peaks) => {
                            painter.rect_filled(cell, 2.0, theme::INSET);
                            cue_media::paint_wave(
                                &painter,
                                cell.shrink2(Vec2::new(2.0, 1.0)),
                                &peaks,
                                if live {
                                    theme::ACCENT
                                } else {
                                    v.weak_text_color()
                                },
                            );
                        }
                        cue_media::Look::Waiting => {
                            media_waiting = true;
                            painter.rect_filled(cell, 2.0, theme::INSET);
                        }
                        cue_media::Look::Held => {
                            media_held = true;
                            painter.rect_filled(cell, 2.0, theme::INSET);
                        }
                        cue_media::Look::Nothing => {}
                    }
                }
                if let Some(collapsed) = fold {
                    // Drawn, not typed: the default font has no triangle glyphs.
                    let mid = egui::pos2(col_x(COL_NAME, rect.left()) + 2.0 + FOLD_W / 2.0, y);
                    let tri = if collapsed {
                        [(-3.0, -5.0), (-3.0, 5.0), (4.0, 0.0)]
                    } else {
                        [(-5.0, -3.0), (5.0, -3.0), (0.0, 4.0)]
                    };
                    painter.add(egui::Shape::convex_polygon(
                        tri.iter()
                            .map(|(dx, dy)| mid + Vec2::new(*dx, *dy))
                            .collect(),
                        text_color,
                        Stroke::NONE,
                    ));
                    cell_dx(
                        COL_NAME,
                        FOLD_W,
                        name_and_variant(show, engine, c),
                        text_color,
                    );
                } else {
                    cell_dx(COL_NAME, 0.0, name_and_variant(show, engine, c), text_color);
                }
                let weak = v.weak_text_color();
                // (A cue following a variant set: the file of the choice in
                // use, by its path; the cue as it plays (a copy) only for
                // the cues that follow a set, for its target's words.)
                let alt = c.played_file(engine.choice_for(show, c));
                let missing = c.kind.media().is_some_and(|m| {
                    let file = alt.unwrap_or(&m.file);
                    !file.as_os_str().is_empty() && st.missing.contains(file)
                        || m.mask.file().is_some_and(|f| st.missing.contains(f))
                });
                let played = engine.played(show, c);
                // Its track matte cue isn't in the show any more.
                let no_matte = c
                    .kind
                    .media()
                    .and_then(|m| m.mask.matte_cue())
                    .is_some_and(|t| show.cue(t).is_none());
                // In a show network: not on every computer yet.
                let lack = net_media::cue_mark(show, st, &played);
                if let Some((_, tip)) = &lack {
                    resp.clone().on_hover_text(tip.as_str());
                }
                // Sent to a display whose monitor isn't connected.
                let dark = c
                    .kind
                    .media()
                    .and_then(|m| m.output)
                    .is_some_and(|o| st.dark_outputs.contains(&o));
                cell_dx(
                    COL_TARGET,
                    0.0,
                    if missing {
                        format!("⚠ missing: {}", cue_target_text(show, &played))
                    } else if no_matte {
                        format!("⚠ no track matte: {}", cue_target_text(show, &played))
                    } else if dark {
                        format!("⚠ {}", cue_target_text(show, &played))
                    } else if lack.is_some() {
                        format!("⏳ {}", cue_target_text(show, &played))
                    } else {
                        group_target_text(show, engine, &played)
                    },
                    match &lack {
                        _ if missing || dark || no_matte => STOP_RED,
                        Some((true, _)) => STOP_RED,
                        Some((false, _)) => PREWAIT,
                        None => weak,
                    },
                );
                cell_dx(COL_FADES, 0.0, fades_text(c), weak);
                cell_dx(
                    COL_PRE_WAIT,
                    0.0,
                    if c.pre_wait > 0.0 {
                        fmt_time(c.pre_wait)
                    } else {
                        String::new()
                    },
                    weak,
                );
                let dur = match status {
                    CueStatus::Playing { elapsed, duration } => match duration {
                        Some(d) => format!("-{}", fmt_time(d - elapsed)),
                        None => fmt_time(elapsed),
                    },
                    _ => match engine.cue_duration(show, c) {
                        Some(Some(d)) if d > 0.0 => fmt_time(d),
                        Some(None) => "∞".into(),
                        _ => String::new(),
                    },
                };
                let dur_color = match status {
                    CueStatus::Playing { .. } => text_color,
                    _ => weak,
                };
                cell_dx(COL_DURATION, 0.0, dur, dur_color);
                cell_dx(
                    COL_CONTINUE,
                    0.0,
                    match c.continue_mode {
                        // (A "start first and enter" group's own isn't
                        // followed; its children's are.)
                        _ if !continue_shown(show, c) => "",
                        ContinueMode::DoNotContinue => "",
                        ContinueMode::AutoContinue => "⏩ auto",
                        ContinueMode::AutoFollow => "⏭ follow",
                        // A newer NewQ's: it doesn't continue here.
                        ContinueMode::Other(_) => "⏸ newer",
                    }
                    .into(),
                    PLAYHEAD,
                );
                if let Some(text) = whole
                    && lack.is_none()
                {
                    resp.clone().on_hover_text(text);
                }
            }
        });
    // Drawn again when the pictures being made may be ready, and when the
    // governor lets those held back go on (never while it pauses them).
    let again = match budget {
        Some(cue_media::Budget::Draw) if media_held => Some(std::time::Duration::from_millis(100)),
        Some(cue_media::Budget::Later(every)) if media_held => Some(every),
        _ => None,
    };
    let again = match (again, media_waiting) {
        (Some(a), true) => Some(a.min(std::time::Duration::from_millis(250))),
        (Some(a), false) => Some(a),
        (None, true) => Some(std::time::Duration::from_millis(250)),
        (None, false) => None,
    };
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("cue_media_again"), again));
    if let Some(a) = again {
        ui.ctx().request_repaint_after(a);
    }
    // What is being dragged, next to the pointer.
    if let Some(d) = &dragged
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let text = match d.0.as_slice() {
            [one] => show
                .cue(*one)
                .map_or_else(String::new, |c| format!("{}  {}", c.number, c.name)),
            many => format!("{} cues", many.len()),
        };
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("cue_drag_ghost"));
        let painter = ui.ctx().layer_painter(layer);
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(14.0), Color32::WHITE);
        let at = egui::Rect::from_min_size(pos + Vec2::new(16.0, 16.0), galley.size()).expand(5.0);
        painter.rect_filled(at, 4.0, Color32::from_black_alpha(215));
        painter.galley(at.min + Vec2::splat(5.0), galley, Color32::WHITE);
    }
}

/// The cue list's columns, in order (`COL_*`).
const COL_MARK: usize = 0;
const COL_NUMBER: usize = 1;
const COL_ICON: usize = 2;
const COL_MEDIA: usize = 3;
const COL_NAME: usize = 4;
const COL_TARGET: usize = 5;
const COL_FADES: usize = 6;
const COL_PRE_WAIT: usize = 7;
const COL_DURATION: usize = 8;
const COL_CONTINUE: usize = 9;
/// The width of the column of pictures and waveforms (`cue_media`).
const MEDIA_COL_W: f32 = 48.0;

/// The cue list's columns, (title, width), for a list `total` wide: Name and
/// Target share what the others leave, Name the larger part.
fn list_columns(total: f32, media: bool) -> [(&'static str, f32); 10] {
    let mut cols = [
        ("", 22.0),
        ("#", 58.0),
        ("", 26.0),
        ("", if media { MEDIA_COL_W } else { 0.0 }),
        ("Name", 0.0),
        ("Target", 0.0),
        ("Fade in / out", 160.0),
        ("Pre-wait", 66.0),
        ("Duration", 76.0),
        ("Cont.", 72.0),
    ];
    let fixed: f32 = cols.iter().map(|c| c.1).sum();
    let rest = (total - fixed).max(220.0);
    let target = (rest * 0.42).clamp(100.0, 360.0);
    cols[COL_TARGET].1 = target;
    cols[COL_NAME].1 = rest - target;
    cols
}

/// How a cue's row shows its progress.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RowProgress {
    Idle,
    /// This much of the row filled: of its length played, or of its pre-wait gone.
    Part {
        frac: f32,
        waiting: bool,
    },
    /// A cue with no end (a still, a loop): the whole row, its strength
    /// (the fill's alpha) rising and falling slowly with the time.
    Open {
        glow: f32,
    },
}

/// How long one pulse of an open-ended cue's row takes, in seconds.
const PULSE_SECS: f64 = 2.4;

/// The progress a row shows for `status` at time `now` (seconds, egui's clock).
fn row_progress(status: &CueStatus, now: f64) -> RowProgress {
    match *status {
        CueStatus::Playing {
            duration: Some(d),
            elapsed,
        } => RowProgress::Part {
            frac: (elapsed / d.max(1e-6)).clamp(0.0, 1.0) as f32,
            waiting: false,
        },
        CueStatus::Playing { duration: None, .. } => {
            let phase = (now / PULSE_SECS).fract() * std::f64::consts::TAU;
            RowProgress::Open {
                glow: (0.38 + 0.14 * phase.sin()) as f32,
            }
        }
        CueStatus::PreWait { remaining, total } => RowProgress::Part {
            frac: (1.0 - remaining / total.max(1e-6)).clamp(0.0, 1.0) as f32,
            waiting: true,
        },
        CueStatus::Idle => RowProgress::Idle,
    }
}

/// A wait for the status bar: "42 s", "12 min", "3 h 05 min".
fn fmt_wait(secs: u32) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min {:02} s", secs / 60, secs % 60),
        _ => format!("{} h {:02} min", secs / 3600, secs % 3600 / 60),
    }
}

/// A cue's name, with its hotkey after it if it has one.
/// `name_with_key`, and for a cue following a variant set the choice in
/// use ("Welcome · French", `show::variants`).
fn name_and_variant(show: &Show, engine: &Engine, c: &Cue) -> String {
    let name = name_with_key(c);
    // What the engine plays (on a follower, the primary's), not what the
    // show's copy says while a switch is on its way.
    match c
        .follows()
        .and_then(|set| show.variant_set(set))
        .and_then(|s| Some(s.choice_name(engine.choice_for(show, c)?).to_string()))
    {
        Some(choice) => format!("{name}   · {choice}"),
        None => name,
    }
}

fn name_with_key(c: &Cue) -> String {
    let mut name = c.name.clone();
    if let Some(k) = &c.hotkey {
        name.push_str(&format!("   [{k}]"));
    }
    if let Some(t) = c.timecode {
        name.push_str(&format!("   @{t}"));
    }
    if let Some(t) = c.clock {
        name.push_str(&format!("   at {t}"));
    }
    name
}

/// The cart: one big button per cue put on it. A click fires the cue, a
/// right click stops it.
fn cart(ui: &mut Ui, show: &Show, engine: &Engine, actions: &mut Vec<Action>) {
    let on_cart: Vec<&Cue> = show.cues.iter().filter(|c| c.cart).collect();
    if on_cart.is_empty() {
        ui.label(
            RichText::new(
                "Nothing on the cart yet. Tick “On cart” in a cue's inspector to add a button for it.",
            )
            .weak(),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(8.0);
        for c in on_cart {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(132.0, 66.0), Sense::click());
            #[cfg(test)]
            ui.data_mut(|d| {
                d.get_temp_mut_or_default::<Vec<(CueId, egui::Rect)>>(egui::Id::new("cart_buttons"))
                    .push((c.id, rect))
            });
            let idx = show.cue_index(c.id).unwrap_or(0);
            let live = show.is_armed(idx);
            let status = engine.status(c.id);
            let v = ui.visuals();
            let painter = ui.painter_at(rect);
            let bg = if resp.hovered() {
                v.widgets.hovered.weak_bg_fill
            } else {
                v.widgets.inactive.weak_bg_fill
            };
            painter.rect_filled(rect, 6.0, bg);
            match status {
                CueStatus::Playing { elapsed, duration } => {
                    let frac = duration
                        .map(|d| (elapsed / d.max(1e-6)).clamp(0.0, 1.0))
                        .unwrap_or(1.0);
                    let mut r = rect;
                    r.set_width(rect.width() * frac as f32);
                    painter.rect_filled(r, 6.0, PLAYING);
                }
                CueStatus::PreWait { remaining, total } => {
                    let mut r = rect;
                    r.set_width(rect.width() * (1.0 - remaining / total.max(1e-6)) as f32);
                    painter.rect_filled(r, 6.0, PREWAIT);
                }
                CueStatus::Idle => {}
            }
            if engine.is_prepared(c.id) {
                painter.circle_filled(rect.right_top() + Vec2::new(-10.0, 10.0), 3.5, GO_GREEN);
            }
            let text = if live {
                v.strong_text_color()
            } else {
                v.weak_text_color()
            };
            painter.rect_stroke(
                rect,
                6.0,
                Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color),
                egui::StrokeKind::Inside,
            );
            let key = c.hotkey.clone().unwrap_or_default();
            painter.text(
                rect.left_top() + Vec2::new(8.0, 6.0),
                egui::Align2::LEFT_TOP,
                key,
                egui::FontId::proportional(13.0),
                PLAYHEAD,
            );
            painter.with_clip_rect(rect.shrink(4.0)).text(
                rect.center() + Vec2::new(0.0, 6.0),
                egui::Align2::CENTER_CENTER,
                &c.name,
                egui::FontId::proportional(15.0),
                text,
            );
            let hint = format!(
                "{} {}\nClick to fire · right-click for more",
                c.number, c.name
            );
            let resp = resp.on_hover_text(hint);
            if resp.clicked() {
                actions.push(Action::FireCue(c.id));
            }
            resp.context_menu(|ui| {
                if ui.button("Stop").clicked() {
                    actions.push(Action::StopCue(c.id));
                    ui.close();
                }
                if ui.button("Fade out").clicked() {
                    actions.push(Action::FadeOutCue(c.id));
                    ui.close();
                }
                if ui.button("Edit").clicked() {
                    actions.push(Action::Select(c.id));
                    ui.close();
                }
            });
        }
    });
}

/// Apply a finished copy of the media to the show's cues.
/// Open a file dialog on a thread of its own, answering with `ask` (which
/// blocks until the dialog is closed). One at a time: a request while one is
/// open is ignored.
fn start_dialog_with(
    st: &mut UiState,
    show: &Show,
    purpose: DialogFor,
    ask: impl FnOnce() -> Option<PathBuf> + Send + 'static,
) {
    if st.dialog.is_some() {
        return;
    }
    let (tx, answer) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("file-dialog".into())
        .spawn(move || {
            let _ = tx.send(ask());
        });
    if spawned.is_ok() {
        st.dialog = Some(OpenDialog {
            purpose,
            answer,
            shown: serde_json::to_string(show).unwrap_or_default(),
        });
    }
}

/// Whether the dialog `purpose` asks for one picture of an image sequence
/// (*Browse…* or *Locate…* for a sequence's cue), not a file of its type.
fn picks_a_frame(show: &Show, purpose: &DialogFor) -> bool {
    match purpose {
        DialogFor::BrowseFile(id, _) | DialogFor::LocateFile(id, _) => show
            .cue(*id)
            .and_then(|c| c.kind.file_media())
            .is_some_and(|m| m.sequence.is_some()),
        DialogFor::AddSequence => true,
        _ => false,
    }
}

/// Open the dialog `purpose` asks for.
fn start_dialog(st: &mut UiState, show: &Show, purpose: DialogFor) {
    #[cfg(test)]
    if let Some(asked) = &mut st.dialogs_asked {
        asked.push(purpose);
        return;
    }
    let name = show.name.clone();
    let show_dir = st
        .show_path
        .as_deref()
        .and_then(|p| p.parent())
        .map(PathBuf::from);
    let kind = purpose.clone();
    let offer = st.seq_offer.clone();
    let a_frame = picks_a_frame(show, &purpose);
    start_dialog_with(st, show, purpose, move || match kind {
        DialogFor::OpenShow => show_dialog().pick_file(),
        // An image sequence's cue is found again, or changed, by one of
        // its pictures (any of them).
        // (Its folder is read here, on the dialog's thread, for the action.)
        DialogFor::BrowseFile(..) | DialogFor::LocateFile(..) if a_frame => {
            let picked = rfd::FileDialog::new()
                .set_title("Choose one picture of the sequence")
                .add_filter("Numbered pictures", crate::media::sequence::EXTENSIONS)
                .pick_file();
            if let Some(p) = &picked {
                sequence_ui::look_beside(&offer, p, false);
            }
            picked
        }
        // A picture may be a frame of a numbered sequence: its folder is
        // read here, on the dialog's thread, for the question.
        DialogFor::AddCue(ty @ (CueType::Image | CueType::Video)) => {
            let picked = media_dialog(ty).pick_file();
            if let Some(p) = &picked {
                sequence_ui::look_beside(&offer, p, false);
            }
            picked
        }
        DialogFor::AddSequence => {
            let picked = rfd::FileDialog::new()
                .set_title("Choose one picture of the sequence")
                .add_filter("Numbered pictures", crate::media::sequence::EXTENSIONS)
                .pick_file();
            if let Some(p) = &picked {
                sequence_ui::look_beside(&offer, p, false);
            }
            picked
        }
        DialogFor::AddSequenceFolder => {
            let picked = rfd::FileDialog::new()
                .set_title("Choose the folder of the sequence")
                .pick_folder();
            if let Some(p) = &picked {
                sequence_ui::look_beside(&offer, p, true);
            }
            picked
        }
        DialogFor::SaveShow => show_dialog()
            .set_file_name(format!("{name}.{SHOW_EXTENSION}"))
            .save_file()
            .map(|p| p.with_extension(SHOW_EXTENSION)),
        DialogFor::AddCue(ty)
        | DialogFor::BrowseFile(_, ty)
        | DialogFor::LocateFile(_, ty)
        | DialogFor::VariantFile(_, _, ty)
        | DialogFor::LocateVariant(_, ty) => media_dialog(ty).pick_file(),
        DialogFor::ExportCueSheet => rfd::FileDialog::new()
            .set_title("Export the cue sheet")
            .set_file_name(format!("{name} cue sheet.html"))
            .add_filter("Web page", &["html"])
            .add_filter("Spreadsheet (CSV)", &["csv"])
            .save_file(),
        DialogFor::RelinkFolder => rfd::FileDialog::new()
            .set_title("Where are the media files now?")
            .pick_folder(),
        DialogFor::SampleGlb(kind) => rfd::FileDialog::new()
            .set_title("Save the sample venue as a 3D model")
            .set_file_name(format!("{}.glb", kind.label()))
            .add_filter("glTF binary", &["glb"])
            .save_file()
            .map(|p| p.with_extension("glb")),
        DialogFor::LocateVenue => rfd::FileDialog::new()
            .set_title("Where is the venue model now?")
            .add_filter("3D models", &["glb", "gltf", "obj"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::LocateScreenModel(_) => rfd::FileDialog::new()
            .set_title("Where is the screens' model now?")
            .add_filter("3D models", &["glb", "gltf", "obj"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::Venue => rfd::FileDialog::new()
            .set_title("A model of the venue")
            .add_filter("3D models", &["glb", "gltf", "obj", "fbx"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::ScreenModel => rfd::FileDialog::new()
            .set_title("A model to make a screen of")
            .add_filter("3D models", &["glb", "gltf", "obj"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::LibraryFolder => rfd::FileDialog::new()
            .set_title("A folder to keep on every computer")
            .pick_folder(),
        DialogFor::RecordFolder(_) => rfd::FileDialog::new()
            .set_title("Record into…")
            .pick_folder(),
        DialogFor::MpcdiFile(_) => rfd::FileDialog::new()
            .set_title("A projector line-up (MPCDI)")
            .add_filter("MPCDI", &["mpcdi"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::LocateMpcdi(_) => rfd::FileDialog::new()
            .set_title("Where is the MPCDI file now?")
            .add_filter("MPCDI", &["mpcdi"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::MaskFile(_) => rfd::FileDialog::new()
            .set_title("A mask picture (white shows the cue)")
            .add_filter("Pictures", &["png", "jpg", "jpeg"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::LocateMask(_) => rfd::FileDialog::new()
            .set_title("Where is the mask picture now?")
            .add_filter("Pictures", &["png", "jpg", "jpeg"])
            .add_filter("All files", &["*"])
            .pick_file(),
        DialogFor::CollectMedia => {
            let mut dialog = rfd::FileDialog::new().set_title("Copy the media into…");
            if let Some(dir) = show_dir {
                dialog = dialog.set_directory(dir);
            }
            dialog.pick_folder()
        }
    });
}

/// How often the media files are checked to be there (seconds).
const MISSING_EVERY: f64 = 1.0;

/// What the check of the media files found (`refresh_missing`): the files
/// that aren't there, and what the venue's and the model screens' models
/// read beside them, as listed then.
type MissingChecked = (
    HashSet<PathBuf>,
    relink::VenueSide,
    relink::ScreenSides,
    HashMap<PathBuf, crate::media::sequence::OnDisk>,
);

/// Keep `st.missing` up to date: take the answer of the check being made, and
/// start another once it is time. The check runs on a thread of its own.
fn refresh_missing(ctx: &egui::Context, show: &Show, st: &mut UiState) {
    let now = ctx.input(|i| i.time);
    if let Some(check) = &st.missing_check {
        match check.try_recv() {
            Ok((missing, side, sides, disk)) => {
                st.missing = missing;
                st.venue_side = side;
                st.screen_sides = sides;
                st.seq_disk = disk;
                st.missing_check = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => st.missing_check = None,
        }
    }
    if st.missing_check.is_some() || st.missing_asked.is_some_and(|t| now - t < MISSING_EVERY) {
        return;
    }
    st.missing_asked = Some(now);
    let mut files: HashSet<PathBuf> = show
        .cues
        .iter()
        .chain(&show.templates)
        .filter_map(|c| c.kind.media())
        .filter(|m| m.sequence_here().is_none())
        .map(|m| m.file.clone())
        .filter(|f| !f.as_os_str().is_empty())
        .collect();
    // Image sequences: each by its first frame, all its frames looked at
    // from one listing of its folder (listed again only when it changes).
    let seqs: Vec<(PathBuf, PathBuf, crate::show::ImageSequence)> = show
        .cues
        .iter()
        .filter_map(|c| c.kind.linked_media())
        .filter(|m| !m.file.as_os_str().is_empty())
        .filter_map(|m| Some((m.file.clone(), m.file.clone(), m.sequence_here().copied()?)))
        .collect();
    let listing = st.seq_listing.clone();
    // The venue model, and (listed there, from the model) what it reads.
    let model = relink::venue_model(show).map(Path::to_path_buf);
    let side = st.venue_side.clone();
    // The model screens' models, and what each reads.
    let screen_models = relink::screen_model_paths(show);
    let sides = st.screen_sides.clone();
    // The displays' MPCDI files.
    files.extend(show.mpcdi_paths());
    // The cues' and templates' mask files.
    files.extend(relink::mask_paths(show));
    // The cues' alternative files (`show::variants`).
    files.extend(relink::variant_paths(show));
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("missing-check".into())
        .spawn(move || {
            let side = match &model {
                Some(m) => {
                    files.insert(m.clone());
                    let side = relink::VenueSide::for_model(side, m);
                    files.extend(side.files.iter().cloned());
                    side
                }
                None => side,
            };
            let sides = relink::ScreenSides::for_models(sides, &screen_models);
            files.extend(screen_models);
            files.extend(sides.files());
            let mut gone: HashSet<PathBuf> = files.into_iter().filter(|f| !f.is_file()).collect();
            let mut disk = HashMap::new();
            let mut listing = listing.lock();
            for (first, file, seq) in &seqs {
                let on = listing.on_disk(file, seq);
                if on.frames < seq.safe().count {
                    gone.insert(first.clone());
                }
                disk.insert(first.clone(), on);
            }
            let folders: HashSet<PathBuf> = seqs
                .iter()
                .filter_map(|(_, f, _)| f.parent().map(Path::to_path_buf))
                .collect();
            listing.retain(&folders);
            let _ = tx.send((gone, side, sides, disk));
        });
    if spawned.is_ok() {
        st.missing_check = Some(rx);
    }
}

/// Open the picker for slides (any number of images) on a thread of its own.
fn start_slide_dialog(st: &mut UiState, group: Option<CueId>) {
    if st.slide_dialog.is_some() || st.dialog.is_some() {
        return;
    }
    let (tx, answer) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("file-dialog".into())
        .spawn(move || {
            let files = media_dialog(CueType::Image)
                .set_title("Choose the images for the slide show")
                .pick_files()
                .unwrap_or_default();
            let _ = tx.send(files);
        });
    if spawned.is_ok() {
        st.slide_dialog = Some(SlideDialog { group, answer });
    }
}

/// Open the picker for a presentation on a thread of its own.
fn start_deck_dialog(st: &mut UiState, list: u32, group: Option<CueId>) {
    if st.deck_dialog.is_some()
        || st.deck_import.is_some()
        || st.slide_dialog.is_some()
        || st.dialog.is_some()
    {
        return;
    }
    st.deck_error = None;
    let (tx, answer) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("file-dialog".into())
        .spawn(move || {
            let file = rfd::FileDialog::new()
                .set_title("Choose the presentation")
                .add_filter(
                    "Presentation",
                    &[
                        "pptx", "ppt", "pps", "ppsx", "pptm", "potx", "odp", "key", "pdf",
                    ],
                )
                .pick_file();
            let _ = tx.send(file);
        });
    if spawned.is_ok() {
        let anchor = st.selected;
        st.deck_dialog = Some(DeckDialog {
            group,
            anchor,
            list,
            answer,
        });
    }
}

/// Where the pictures of `deck` go: a new folder for each import, beside the
/// deck (else in the log folder), so that nothing already there is touched and
/// an earlier import's pictures stay where its cues expect them.
fn deck_pictures_folder(deck: &std::path::Path) -> PathBuf {
    let stem = deck.file_stem().map_or_else(
        || "slides".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let bases = [
        deck.parent().map(|d| d.join(format!("{stem} slides"))),
        Some(crate::crash::log_dir().join("slides").join(&stem)),
    ];
    for base in bases.into_iter().flatten() {
        for n in 0..100 {
            let dir = base.join(if n == 0 {
                format!("import-{at}")
            } else {
                format!("import-{at}-{n}")
            });
            // `create_dir` fails if it is there already: only a folder made now is used.
            if std::fs::create_dir_all(&base).is_ok() && std::fs::create_dir(&dir).is_ok() {
                return dir;
            }
        }
    }
    crate::crash::log_dir()
        .join("slides")
        .join(format!("{stem}-{at}"))
}

/// Start turning `deck` into pictures.
fn start_deck_import(
    st: &mut UiState,
    (group, anchor, list): (Option<CueId>, Option<CueId>, u32),
    deck: PathBuf,
) {
    let name = deck.file_stem().map_or_else(
        || "Slide show".to_string(),
        |s| s.to_string_lossy().into_owned(),
    );
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (tx, answer) = std::sync::mpsc::channel();
    let (cancel2, name2) = (cancel.clone(), name.clone());
    let spawned = std::thread::Builder::new()
        .name("slides-export".into())
        .spawn(move || {
            let out = deck_pictures_folder(&deck);
            let result = crate::slides_export::export(&deck, &out, &cancel2).map(|made| {
                // The file's own timing, where it is a PowerPoint file we can read.
                let read = crate::pptx::read(&deck);
                let (slides, note) = match &read {
                    Ok(described) => {
                        let slides =
                            crate::slides_export::match_timings(made.files.clone(), described);
                        let used = slides.len() != made.files.len()
                            || slides.iter().any(|(_, a, f)| a.is_some() || f.is_some());
                        let note = (!used && made.files.len() != described.len()).then(|| {
                            "The number of pictures didn't match the slides in the file, so its timings were not used.".to_string()
                        });
                        (slides, note)
                    }
                    Err(_) => (
                        made.files.iter().map(|f| (f.clone(), None, None)).collect(),
                        None,
                    ),
                };
                let advance = if slides.iter().any(|s| s.1.is_some()) {
                    Advance::Automatic
                } else {
                    Advance::OnGo
                };
                Imported {
                    name: name2,
                    slides,
                    advance,
                    how: made.how,
                    note,
                }
            });
            let _ = tx.send(result);
        });
    if spawned.is_ok() {
        st.deck_import = Some(DeckImport {
            group,
            anchor,
            list,
            name,
            cancel,
            answer,
            started: std::time::Instant::now(),
        });
    }
}

/// Take what the presentation dialog and the picture-making have answered.
fn poll_deck(ctx: &egui::Context, st: &mut UiState, actions: &mut Vec<Action>) {
    if let Some(d) = &st.deck_dialog {
        match d.answer.try_recv() {
            Ok(file) => {
                let target = (d.group, d.anchor, d.list);
                st.deck_dialog = None;
                if let Some(deck) = file {
                    start_deck_import(st, target, deck);
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => st.deck_dialog = None,
        }
    }
    let Some(job) = &st.deck_import else { return };
    match job.answer.try_recv() {
        Ok(Ok(done)) => {
            let (group, anchor, list) = (job.group, job.anchor, job.list);
            st.deck_import = None;
            log::info!(
                "slides: {} pictures from {} made by {}",
                done.slides.len(),
                done.name,
                done.how
            );
            if let Some(note) = done.note {
                st.deck_error = Some(note);
            }
            actions.push(Action::ImportSlides(
                group,
                (anchor, list),
                done.name,
                done.slides,
                done.advance,
            ));
        }
        Ok(Err(e)) => {
            st.deck_import = None;
            if e != "cancelled" {
                st.deck_error = Some(e);
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => st.deck_import = None,
    }
}

/// The window that says a presentation is being turned into pictures, or why
/// it couldn't be.
fn deck_window(ctx: &egui::Context, st: &mut UiState) {
    if let Some(job) = &st.deck_import {
        egui::Window::new("Slides from a presentation")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "Getting the slides of {}… ({} s)",
                        job.name,
                        job.started.elapsed().as_secs()
                    ));
                });
                ui.label(
                    RichText::new(
                        "The presentation is opened by the program on this computer (PowerPoint, Keynote or LibreOffice), which may flash on screen.",
                    )
                    .weak()
                    .small(),
                );
                if ui.button("Cancel").clicked() {
                    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
    } else if let Some(text) = st.deck_error.clone() {
        let mut close = false;
        egui::Window::new("Slides from a presentation")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(text);
                if ui.button("OK").clicked() {
                    close = true;
                }
            });
        if close {
            st.deck_error = None;
        }
    }
}

/// Take the images chosen for a slide show when the dialog has closed.
fn poll_slide_dialog(ctx: &egui::Context, st: &mut UiState, actions: &mut Vec<Action>) {
    let Some(d) = &st.slide_dialog else { return };
    match d.answer.try_recv() {
        Ok(files) => {
            let group = d.group;
            st.slide_dialog = None;
            if !files.is_empty() {
                actions.push(Action::AddSlides(group, files));
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => st.slide_dialog = None,
    }
}

/// Take the answer of the open file dialog when it has come.
fn poll_dialog(ctx: &egui::Context, show: &Show, st: &mut UiState, actions: &mut Vec<Action>) {
    let Some(dialog) = &st.dialog else { return };
    match dialog.answer.try_recv() {
        Ok(answer) => {
            let Some(dialog) = st.dialog.take() else {
                return;
            };
            if let Some(path) = answer {
                let changed = serde_json::to_string(show).is_ok_and(|now| now != dialog.shown);
                actions.push(dialog.purpose.answer(path, changed));
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => st.dialog = None,
    }
}

/// Take the answer of a folder search when it has come, and relink with it.
fn poll_folder_search(ctx: &egui::Context, show: &mut Show, st: &mut UiState) {
    let Some(search) = &st.folder_search else {
        return;
    };
    let Some(result) = search.poll() else {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        return;
    };
    let (root, wanted) = (search.root.clone(), search.wanted);
    st.folder_search = None;
    // Its own step in the undo history, apart from any edit in progress.
    st.history.end_burst();
    relink::relink(show, &result.found);
    st.history.observe(
        &serde_json::to_string(show).unwrap_or_default(),
        ctx.input(|i| i.time),
    );
    st.history.end_burst();
    let mut note = format!(
        "Found {} of {wanted} missing files in {}.",
        result.found.len(),
        root.display()
    );
    if result.stopped {
        note.push_str(" The search was stopped.");
    } else if result.timed_out {
        note.push_str(" It stopped at the time limit before looking everywhere.");
    }
    st.media_note = note;
}

fn poll_collect(ctx: &egui::Context, show: &mut Show, st: &mut UiState) {
    let Some(job) = &st.collect_job else { return };
    match job.done.try_recv() {
        Ok(result) => {
            let dest = job.dest.clone();
            st.collect_job = None;
            // Its own step in the undo history, apart from any edit in progress.
            st.history.end_burst();
            let linked = relink::relink(show, &result.moved);
            st.history.observe(
                &serde_json::to_string(show).unwrap_or_default(),
                ctx.input(|i| i.time),
            );
            st.history.end_burst();
            let mut note = format!(
                "Copied {} file{} into {}",
                result.copied,
                if result.copied == 1 { "" } else { "s" },
                dest.display()
            );
            if result.already_there > 0 {
                note.push_str(&format!(" ({} were already there)", result.already_there));
            }
            note.push_str(&format!(
                "; {} now {} the copies.",
                linked.words(),
                if linked.one() { "uses" } else { "use" }
            ));
            if let Some((file, why)) = result.failed.first() {
                note.push_str(&format!(
                    " {} could not be copied (first: {}: {why}).",
                    result.failed.len(),
                    file.display()
                ));
            }
            st.media_note = note;
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            st.collect_job = None;
            st.media_note = "Copying stopped unexpectedly.".into();
        }
    }
}

/// The media window: every file the show uses, which are missing, finding
/// them again, and copying them all into one folder.
/// The About window: the logo, the version, the licence and where the logs are.
fn about_window(ctx: &egui::Context, st: &mut UiState) {
    if !st.show_about {
        return;
    }
    let logo = st
        .about_logo
        .get_or_insert_with(|| {
            ctx.load_texture(
                "newq-logo",
                crate::branding::icon_image(),
                egui::TextureOptions::LINEAR,
            )
        })
        .clone();
    let mut open = true;
    egui::Window::new("About NewQ")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.image(egui::load::SizedTexture::new(logo.id(), Vec2::splat(96.0)));
                ui.vertical(|ui| {
                    ui.label(RichText::new("NewQ").size(28.0).strong());
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label(
                        RichText::new("Cue-based playback for theatre and live events")
                            .weak()
                            .small(),
                    );
                });
            });
            ui.separator();
            ui.label("Free software, under the MIT or Apache-2.0 licence.");
            ui.hyperlink_to("github.com/r2a42/NewQ", "https://github.com/r2a42/NewQ");
            ui.label(
                RichText::new(format!("Logs: {}", crate::crash::log_dir().display()))
                    .weak()
                    .small(),
            );
        });
    st.show_about = open;
}

/// What *Convert to Hap* adds for a NotchLC film: it is made for playback
/// already, and Hap drops its 12 bits.
pub(crate) fn notchlc_to_hap() -> String {
    format!(
        "This film is NotchLC, already made for playback, with 12-bit luma that a 16-bit \
         display keeps (all of it up to half white). Here the processor decodes it (FFmpeg has no graphics-card decoder for \
         NotchLC), so convert it only if this computer can't keep up (late frames in {} or {}): \
         Hap plays with less work, at 8 bits.",
        settings::STATISTICS_ITEM.path(),
        settings::TEST_MODE_ITEM.path(),
    )
}

/// Whether a video file's row offers *Convert to Hap* (it has a picture
/// and isn't Hap), and the note the menu adds: Some(None) offers it with
/// none, Some(Some(note)) with one (NotchLC: `notchlc_to_hap`).
fn hap_offer(info: &crate::media::ffmpeg::MediaInfo) -> Option<Option<String>> {
    let v = info.video.as_ref()?;
    match v.codec.as_str() {
        "hap" => None,
        "notchlc" => Some(Some(notchlc_to_hap())),
        _ => Some(None),
    }
}

/// The line under a cue's file: "1920×1080 · 25.00 fps · NotchLC · 12-bit
/// · 0:10.0 · no audio". A still or an image sequence has no coding words
/// (`coding_words`; `read_here` as it says).
fn file_info_words(i: &crate::media::ffmpeg::MediaInfo, sequence: bool, read_here: bool) -> String {
    let mut parts = Vec::new();
    if let Some(v) = &i.video {
        parts.push(format!("{}×{}", v.width, v.height));
        if !i.is_still {
            parts.push(format!("{:.2} fps", v.fps));
            let coding = crate::media::ffmpeg::coding_words(v, read_here);
            if !coding.is_empty() && !sequence {
                parts.push(coding);
            }
        }
    }
    if let Some(d) = i.duration {
        parts.push(fmt_time(d));
    }
    parts.push(if i.has_audio {
        "audio".into()
    } else {
        "no audio".into()
    });
    parts.join(" · ")
}

/// The words of a Media manager row's coding: a film's (not a still's, a
/// sequence's or a missing file's) `coding_words`, once read. Asking reads
/// the file (once; the cue list doesn't ask for every cue's file).
fn media_row_coding(
    probes: &mut crate::media::ProbeCache,
    ff: Option<&crate::media::ffmpeg::Ffmpeg>,
    m: &MediaCue,
    missing: bool,
) -> Option<String> {
    if missing || m.sequence.is_some() || m.file.as_os_str().is_empty() {
        return None;
    }
    let video = match probes.get(ff, &m.file) {
        ProbeState::Ready(info) if !info.is_still => info.video.clone()?,
        _ => return None,
    };
    let words = crate::media::ffmpeg::coding_words(&video, probes.read_here(&m.file));
    (!words.is_empty()).then_some(words)
}

/// What the Media manager says of an image sequence under its path: "2400
/// frames · 1.2 GB", or how many of them are missing.
fn sequence_row_words(
    seq: &crate::show::ImageSequence,
    disk: Option<&crate::media::sequence::OnDisk>,
) -> String {
    let count = seq.safe().count;
    match disk {
        None => format!("Image sequence of {count} frames"),
        Some(d) if d.frames >= count => format!(
            "Image sequence of {count} frames · {}",
            crate::net::store::space::words(d.bytes)
        ),
        Some(d) => format!(
            "Image sequence: {} of its {count} frames are missing",
            count - d.frames
        ),
    }
}

fn media_window(
    ctx: &egui::Context,
    show: &Show,
    probes: &mut crate::media::ProbeCache,
    ff: Option<&crate::media::ffmpeg::Ffmpeg>,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    if !st.show_media {
        return;
    }
    let mut open = true;
    egui::Window::new("Media manager")
        .open(&mut open)
        .default_width(620.0)
        .default_height(360.0)
        .show(ctx, |ui| {
            let files: Vec<(&Cue, &MediaCue)> = show
                .cues
                .iter()
                .filter_map(|c| c.kind.linked_media().map(|m| (c, m)))
                .filter(|(_, m)| !m.file.as_os_str().is_empty())
                .collect();
            let missing = relink::missing_among(show, &st.missing);
            // The 3D stage's venue model and the files it reads beside it.
            let venue_files = relink::venue_files(show, &st.venue_side);
            let venue_gone = relink::venue_missing_among(show, &st.venue_side, &st.missing);
            let model_gone = relink::venue_model(show).filter(|m| st.missing.contains(*m));
            // The model files the screens are made of, and what they read.
            let screen_models = relink::screen_models(show, &st.screen_sides);
            let screen_files: usize = screen_models.iter().map(|m| m.files.len()).sum();
            let screens_gone = relink::screen_missing_among(show, &st.screen_sides, &st.missing);
            // The displays' MPCDI files.
            let mpcdi_files = relink::mpcdi_files(show);
            let mpcdi_gone = relink::mpcdi_missing_among(show, &st.missing);
            // The templates' files (a text template's font).
            let template_files = relink::template_files(show);
            let templates_gone = relink::templates_missing_among(show, &st.missing);
            // The cues' and templates' mask files.
            let mask_files = relink::mask_files(show);
            let masks_gone = relink::mask_missing_among(show, &st.missing);
            // The cues' alternative files (`show::variants`).
            let variant_files = relink::variant_files(show);
            let variants_gone = relink::variant_missing_among(show, &st.missing);
            // What the search of the computer has found so far, best match first.
            let found = st.search.as_ref().map(|s| s.state());
            // What can be looked for: the cues' files and the models.
            let wanted: Vec<PathBuf> = {
                let mut v: Vec<PathBuf> = missing.iter().map(|m| m.1.clone()).collect();
                v.extend(model_gone.map(Path::to_path_buf));
                v.extend(
                    screen_models
                        .iter()
                        .map(|m| m.files[0].clone())
                        .filter(|f| st.missing.contains(f)),
                );
                v.extend(mpcdi_gone.iter().cloned());
                v.extend(templates_gone.iter().cloned());
                v.extend(masks_gone.iter().cloned());
                v.extend(variants_gone.iter().cloned());
                v.sort();
                v.dedup();
                v
            };
            let all_files = files.len()
                + venue_files.len()
                + screen_files
                + mpcdi_files.len()
                + template_files.len()
                + mask_files.len()
                + variant_files.len();
            let all_missing = missing.len()
                + venue_gone.len()
                + screens_gone.len()
                + mpcdi_gone.len()
                + templates_gone.len()
                + masks_gone.len()
                + variants_gone.len();
            let suggested = found
                .as_ref()
                .map(|f| relink::suggestions(&f.hits, &wanted))
                .unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                if all_missing == 0 {
                    ui.label(
                        RichText::new(format!("All {all_files} files are in place."))
                            .color(GO_GREEN),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{all_missing} of {all_files} files can't be found."
                        ))
                        .color(STOP_RED),
                    );
                }
            });
            net_media::missing_note(ui, st, all_missing);
            for f in &templates_gone {
                ui.label(
                    RichText::new(format!(
                        "A cue template's font file can't be found: {}",
                        f.display()
                    ))
                    .color(STOP_RED),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !wanted.is_empty() && st.folder_search.is_none(),
                        egui::Button::new("Search a folder for missing files…"),
                    )
                    .on_hover_text(
                        "Looks in the folder you choose, and everything inside it, for files \
                         with the same names.",
                    )
                    .clicked()
                {
                    actions.push(Action::AskFile(DialogFor::RelinkFolder));
                }
                let searching = found.as_ref().is_some_and(|f| !f.done);
                if ui
                    .add_enabled(
                        !wanted.is_empty() && !searching,
                        egui::Button::new("Find on this computer"),
                    )
                    .on_hover_text(
                        "Searches this computer's folders and disks for files with the same \
                         names and suggests them. The show's own folder and the usual media \
                         folders go first, so likely matches turn up quickly.",
                    )
                    .clicked()
                {
                    actions.push(Action::FindOnComputer);
                }
                if ui
                    .add_enabled(
                        all_files > 0 && st.collect_job.is_none(),
                        egui::Button::new("Copy all media into a folder…"),
                    )
                    .on_hover_text(
                        "Copies every file the show uses into one folder and points the cues \
                         at the copies, so the show and the folder can move together.",
                    )
                    .clicked()
                {
                    actions.push(Action::AskFile(DialogFor::CollectMedia));
                }
            });
            if let Some(f) = &found {
                ui.horizontal(|ui| {
                    if !f.done {
                        ui.spinner();
                        ui.label(format!(
                            "Searching… {} folders looked through, {} suggested so far",
                            f.folders,
                            suggested.len()
                        ));
                        if ui.small_button("Stop").clicked()
                            && let Some(s) = &st.search
                        {
                            s.stop();
                        }
                    } else {
                        let how = if f.timed_out {
                            "Stopped after the time limit"
                        } else {
                            "Searched everywhere"
                        };
                        ui.label(
                            RichText::new(format!(
                                "{how} ({} folders): {} of {} missing files have a suggestion.",
                                f.folders,
                                suggested.len(),
                                wanted.len()
                            ))
                            .weak(),
                        );
                    }
                    if !suggested.is_empty()
                        && ui
                            .button(format!("Use all suggestions ({})", suggested.len()))
                            .clicked()
                    {
                        actions.push(Action::RelinkMany(
                            suggested
                                .iter()
                                .filter_map(|(old, c)| Some((old.clone(), c.first()?.clone())))
                                .collect(),
                        ));
                    }
                });
            }
            if let Some(search) = &st.folder_search {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Searching {}…", search.root.display()));
                    if ui.small_button("Stop").clicked() {
                        search.stop();
                    }
                });
            }
            if let Some(job) = &st.collect_job {
                let done = job.progress.load(std::sync::atomic::Ordering::Relaxed);
                ui.add(
                    egui::ProgressBar::new(done as f32 / job.total.max(1) as f32).text(format!(
                        "Copying {done} of {} into {}",
                        job.total,
                        job.dest.display()
                    )),
                );
            }
            if !st.media_note.is_empty() {
                ui.label(RichText::new(&st.media_note).color(PLAYHEAD));
            }
            ui.separator();
            ui.set_min_width(560.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("media_files")
                    .num_columns(3)
                    .spacing([12.0, 4.0])
                    .striped(true)
                    .show(ui, |ui| {
                        for (cue, m) in &files {
                            // What the background check last found: asking the
                            // disk here, for every file every frame, would hold
                            // the show up on a slow or unplugged drive.
                            // (A sequence is missing by its pattern, looked
                            // for and suggested by its first frame.)
                            let handle = relink::sought(m);
                            let gone = st.missing.contains(&m.file);
                            ui.label(if gone {
                                RichText::new("⚠").color(STOP_RED)
                            } else {
                                RichText::new("✔").color(GO_GREEN)
                            });
                            ui.vertical(|ui| {
                                ui.set_min_width(420.0);
                                ui.add(
                                    egui::Label::new(format!("{}  {}", cue.number, cue.name))
                                        .truncate(),
                                );
                                let path_color = if gone {
                                    STOP_RED
                                } else {
                                    ui.visuals().weak_text_color()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(m.file.display().to_string())
                                            .small()
                                            .color(path_color),
                                    )
                                    .truncate(),
                                );
                                // A film's coding, once read (`coding_words`:
                                // "NotchLC · 12-bit").
                                let coding = media_row_coding(probes, ff, m, gone);
                                if let Some(words) = coding {
                                    ui.add(
                                        egui::Label::new(RichText::new(words).small().weak())
                                            .truncate(),
                                    );
                                }
                                // An image sequence is one row: its frames
                                // and their size, not a row for each.
                                if let Some(seq) = &m.sequence {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(sequence_row_words(
                                                seq,
                                                st.seq_disk.get(&m.file),
                                            ))
                                            .small()
                                            .color(path_color),
                                        )
                                        .truncate(),
                                    );
                                }
                                if gone
                                    && let Some(best) =
                                        suggested.get(&handle).and_then(|o| o.first())
                                {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("Suggested: {}", best.display()))
                                                .small()
                                                .color(GO_GREEN),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                            ui.horizontal(|ui| {
                                if gone && let Some(options) = suggested.get(&handle) {
                                    if let Some(best) = options.first()
                                        && ui
                                            .button("Use suggestion")
                                            .on_hover_text(best.display().to_string())
                                            .clicked()
                                    {
                                        actions.push(Action::RelinkCue(cue.id, best.clone()));
                                    }
                                    if options.len() > 1 {
                                        egui::ComboBox::from_id_salt(("others", cue.id))
                                            .selected_text(format!("{} more", options.len() - 1))
                                            .show_ui(ui, |ui| {
                                                for o in options.iter().skip(1).take(12) {
                                                    if ui
                                                        .selectable_label(
                                                            false,
                                                            o.display().to_string(),
                                                        )
                                                        .clicked()
                                                    {
                                                        actions.push(Action::RelinkCue(
                                                            cue.id,
                                                            o.clone(),
                                                        ));
                                                    }
                                                }
                                            });
                                    }
                                }
                                if gone && ui.button("Locate…").clicked() {
                                    actions.push(Action::AskFile(DialogFor::LocateFile(
                                        cue.id,
                                        cue.kind.cue_type(),
                                    )));
                                }
                            });
                            ui.end_row();
                        }
                        venue_rows(ui, &venue_files, st, &suggested, actions);
                        for m in &screen_models {
                            screen_model_rows(ui, m, st, &suggested, actions);
                        }
                        for (f, displays) in &mpcdi_files {
                            mpcdi_file_row(ui, f, displays, st, &suggested, actions);
                        }
                        for (f, cues) in &mask_files {
                            mask_file_row(ui, f, cues, st, &suggested, actions);
                        }
                        for (f, cues) in &variant_files {
                            variant_file_row(ui, f, cues, st, &suggested, actions);
                        }
                    });
            });
        });
    if !open {
        // Closing the window ends the search.
        st.search = None;
    }
    st.show_media = open;
}

/// The media window's rows for the 3D stage's venue: its model (found
/// again like a cue's file), then the files it reads beside it (`files`,
/// the model first), which can only be put back beside it.
fn venue_rows(
    ui: &mut Ui,
    files: &[PathBuf],
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    let Some(model) = files.first() else {
        return;
    };
    for (i, f) in files.iter().enumerate() {
        let gone = st.missing.contains(f);
        ui.label(if gone {
            RichText::new("⚠").color(STOP_RED)
        } else {
            RichText::new("✔").color(GO_GREEN)
        });
        ui.vertical(|ui| {
            ui.set_min_width(420.0);
            ui.label(if i == 0 {
                "3D stage: the venue model"
            } else {
                "3D stage: a file the venue model uses"
            });
            let color = if gone {
                STOP_RED
            } else {
                ui.visuals().weak_text_color()
            };
            ui.add(
                egui::Label::new(RichText::new(f.display().to_string()).small().color(color))
                    .truncate(),
            );
            if gone && i == 0 {
                if let Some(best) = suggested.get(f).and_then(|o| o.first()) {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Suggested: {}", best.display()))
                                .small()
                                .color(GO_GREEN),
                        )
                        .truncate(),
                    );
                }
            } else if gone {
                let folder = model.parent().unwrap_or(model);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "The model looks for it here. Put it back in {} (or find the model \
                             again, if it moved with its files).",
                            folder.display()
                        ))
                        .small()
                        .weak(),
                    )
                    .wrap(),
                );
            }
        });
        ui.horizontal(|ui| {
            if gone && i == 0 {
                if let Some(best) = suggested.get(f).and_then(|o| o.first())
                    && ui
                        .button("Use suggestion")
                        .on_hover_text(best.display().to_string())
                        .clicked()
                {
                    actions.push(Action::RelinkVenue(best.clone()));
                }
                if ui.button("Locate…").clicked() {
                    actions.push(Action::AskFile(DialogFor::LocateVenue));
                }
            }
        });
        ui.end_row();
    }
}

/// The media window's rows for a model file the 3D stage's screens are made
/// of: the model (found again like a cue's file), then the files it reads
/// beside it, which can only be put back beside it.
/// The media window's row for a mask file the cues `cues` use (and
/// templates): found again like a cue's file.
fn mask_file_row(
    ui: &mut Ui,
    f: &PathBuf,
    cues: &[String],
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    file_row(
        ui,
        f,
        &mask_file_words(cues),
        st,
        suggested,
        actions,
        (Action::RelinkMask, DialogFor::LocateMask(f.clone())),
    );
}

/// The media window's row for an alternative file the cues `cues` give for
/// a variant choice (“3 Welcome” (French)): found again like a cue's file.
fn variant_file_row(
    ui: &mut Ui,
    f: &PathBuf,
    cues: &[String],
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    let names = cues.join(", ");
    let ty = suggested_type(f);
    file_row(
        ui,
        f,
        &format!("The variant file of {names}"),
        st,
        suggested,
        actions,
        (
            Action::RelinkVariant,
            DialogFor::LocateVariant(f.clone(), ty),
        ),
    );
}

/// The kind of media a file is, by its name, for the dialog's filter.
fn suggested_type(f: &Path) -> CueType {
    let ext = f
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "wav" | "mp3" | "aif" | "aiff" | "flac" | "ogg" | "m4a" => CueType::Audio,
        "png" | "jpg" | "jpeg" | "tif" | "tiff" | "bmp" | "exr" => CueType::Image,
        _ => CueType::Video,
    }
}

/// A Media manager row for a file found again like a cue's: a mark, the
/// words saying what uses it, the path (red when missing), the suggestion,
/// and *Use suggestion* / *Locate…* (`then`: the relink and the dialog).
fn file_row(
    ui: &mut Ui,
    f: &PathBuf,
    words: &str,
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
    then: (fn(PathBuf, PathBuf) -> Action, DialogFor),
) {
    let gone = st.missing.contains(f);
    ui.label(if gone {
        RichText::new("⚠").color(STOP_RED)
    } else {
        RichText::new("✔").color(GO_GREEN)
    });
    ui.vertical(|ui| {
        ui.set_min_width(420.0);
        ui.add(egui::Label::new(words).truncate());
        let color = if gone {
            STOP_RED
        } else {
            ui.visuals().weak_text_color()
        };
        ui.add(
            egui::Label::new(RichText::new(f.display().to_string()).small().color(color))
                .truncate(),
        );
        if gone && let Some(best) = suggested.get(f).and_then(|o| o.first()) {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Suggested: {}", best.display()))
                        .small()
                        .color(GO_GREEN),
                )
                .truncate(),
            );
        }
    });
    ui.horizontal(|ui| {
        if gone {
            if let Some(best) = suggested.get(f).and_then(|o| o.first())
                && ui
                    .button("Use suggestion")
                    .on_hover_text(best.display().to_string())
                    .clicked()
            {
                actions.push(then.0(f.clone(), best.clone()));
            }
            if ui.button("Locate…").clicked() {
                actions.push(Action::AskFile(then.1.clone()));
            }
        }
    });
    ui.end_row();
}

/// What a mask file's row in the Media manager says it is.
fn mask_file_words(cues: &[String]) -> String {
    let names = cues
        .iter()
        .map(|n| format!("\u{201c}{n}\u{201d}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("The mask picture of {names}")
}

/// The media window's row for an MPCDI file the displays `displays` use:
/// found again like a cue's file.
fn mpcdi_file_row(
    ui: &mut Ui,
    f: &PathBuf,
    displays: &[String],
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    let gone = st.missing.contains(f);
    ui.label(if gone {
        RichText::new("⚠").color(STOP_RED)
    } else {
        RichText::new("✔").color(GO_GREEN)
    });
    let names = displays
        .iter()
        .map(|n| format!("\u{201c}{n}\u{201d}"))
        .collect::<Vec<_>>()
        .join(", ");
    ui.vertical(|ui| {
        ui.set_min_width(420.0);
        ui.add(
            egui::Label::new(if displays.len() == 1 {
                format!("Display {names}'s MPCDI file")
            } else {
                format!("The MPCDI file of displays {names}")
            })
            .truncate(),
        );
        let color = if gone {
            STOP_RED
        } else {
            ui.visuals().weak_text_color()
        };
        ui.add(
            egui::Label::new(RichText::new(f.display().to_string()).small().color(color))
                .truncate(),
        );
        if gone && let Some(best) = suggested.get(f).and_then(|o| o.first()) {
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Suggested: {}", best.display()))
                        .small()
                        .color(GO_GREEN),
                )
                .truncate(),
            );
        }
    });
    ui.horizontal(|ui| {
        if gone {
            if let Some(best) = suggested.get(f).and_then(|o| o.first())
                && ui
                    .button("Use suggestion")
                    .on_hover_text(best.display().to_string())
                    .clicked()
            {
                actions.push(Action::RelinkMpcdi(f.clone(), best.clone()));
            }
            let r = ui.button("Locate…");
            stage_edit::note(ui, &format!("Media ▸ {} ▸ Locate", f.display()), &r);
            if r.clicked() {
                actions.push(Action::AskFile(DialogFor::LocateMpcdi(f.clone())));
            }
        }
    });
    ui.end_row();
}

fn screen_model_rows(
    ui: &mut Ui,
    model: &relink::ScreenModel,
    st: &UiState,
    suggested: &HashMap<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    let Some(file) = model.files.first() else {
        return;
    };
    let names = model
        .screens
        .iter()
        .map(|n| format!("\u{201c}{n}\u{201d}"))
        .collect::<Vec<_>>()
        .join(", ");
    let whose = if model.screens.len() == 1 {
        format!("3D stage: screen {names}'s model")
    } else {
        format!("3D stage: the model of screens {names}")
    };
    for (i, f) in model.files.iter().enumerate() {
        let gone = st.missing.contains(f);
        ui.label(if gone {
            RichText::new("⚠").color(STOP_RED)
        } else {
            RichText::new("✔").color(GO_GREEN)
        });
        ui.vertical(|ui| {
            ui.set_min_width(420.0);
            if i == 0 {
                ui.add(egui::Label::new(whose.as_str()).truncate());
            } else {
                ui.label("3D stage: a file a screen's model uses");
            }
            let color = if gone {
                STOP_RED
            } else {
                ui.visuals().weak_text_color()
            };
            ui.add(
                egui::Label::new(RichText::new(f.display().to_string()).small().color(color))
                    .truncate(),
            );
            if gone && i == 0 {
                if let Some(best) = suggested.get(f).and_then(|o| o.first()) {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Suggested: {}", best.display()))
                                .small()
                                .color(GO_GREEN),
                        )
                        .truncate(),
                    );
                }
            } else if gone {
                let folder = file.parent().unwrap_or(file);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "The model looks for it here. Put it back in {} (or find the model \
                             again, if it moved with its files).",
                            folder.display()
                        ))
                        .small()
                        .weak(),
                    )
                    .wrap(),
                );
            }
        });
        ui.horizontal(|ui| {
            if gone && i == 0 {
                if let Some(best) = suggested.get(f).and_then(|o| o.first())
                    && ui
                        .button("Use suggestion")
                        .on_hover_text(best.display().to_string())
                        .clicked()
                {
                    actions.push(Action::RelinkScreenModel(f.clone(), best.clone()));
                }
                if ui.button("Locate…").clicked() {
                    actions.push(Action::AskFile(DialogFor::LocateScreenModel(f.clone())));
                }
            }
        });
        ui.end_row();
    }
}

fn secs_short(t: f64) -> String {
    format!("{t:.1}s")
}

/// The cue list's "Fade in / out" column: a cue's built-in transition and fade-out.
pub(crate) fn fades_text(c: &Cue) -> String {
    let Some(m) = c.kind.media() else {
        return String::new();
    };
    let visual = c.kind.cue_type() != CueType::Audio;
    let entry = match (visual, m.transition) {
        (true, Transition::Cut) => "Cut".to_string(),
        (true, Transition::FadeIn) | (false, _) if m.fade_in <= 0.0 => String::new(),
        (true, t) => format!("{} {}", t.short_label(), secs_short(m.fade_in)),
        (false, _) => format!("Fade in {}", secs_short(m.fade_in)),
    };
    match (entry.is_empty(), m.fade_out > 0.0) {
        (_, false) => entry,
        (true, true) => format!("out {}", secs_short(m.fade_out)),
        (false, true) => format!("{entry} · out {}", secs_short(m.fade_out)),
    }
}

fn cue_context_menu(
    ui: &mut Ui,
    c: &Cue,
    groups: &[(CueId, String)],
    lists: &[(u32, String)],
    show_mode: bool,
    picked: &[CueId],
    actions: &mut Vec<Action>,
) {
    // Right-clicking a cue of the selection keeps the selection.
    if !picked.contains(&c.id) {
        actions.push(Action::MenuOpened(c.id));
        actions.push(Action::Select(c.id));
    }
    if ui.button("▶ Fire").clicked() {
        actions.push(Action::FireCue(c.id));
        ui.close();
    }
    let a = ui
        .button("🎧 Audition")
        .on_hover_text("Hear and see this cue here alone, never in the house (Ctrl+Shift+A)");
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("menu_audition"), a.rect));
    if a.clicked() {
        actions.push(Action::AuditionFromMenu(c.id));
        ui.close();
    }
    if ui.button("Fade out").clicked() {
        actions.push(Action::FadeOutCue(c.id));
        ui.close();
    }
    if ui.button("⏹ Stop").clicked() {
        actions.push(Action::StopCue(c.id));
        ui.close();
    }
    // Show mode is for running the show: nothing below changes it.
    if show_mode {
        return;
    }
    if let Some(m) = c
        .kind
        .media()
        .filter(|_| c.kind.cue_type() != CueType::Audio)
    {
        ui.separator();
        ui.label(RichText::new("Transition").weak());
        for t in Transition::ALL {
            if ui.radio(m.transition == t, t.label()).clicked() {
                actions.push(Action::SetTransition(c.id, t));
                ui.close();
            }
        }
    }
    ui.separator();
    if lists.len() > 1 {
        ui.menu_button("Move to list", |ui| {
            for (id, name) in lists.iter().filter(|(id, _)| *id != c.list) {
                if ui.button(name).clicked() {
                    actions.push(Action::MoveToList(c.id, *id));
                    ui.close();
                }
            }
        });
    }
    ui.menu_button("Colour", |ui| {
        for color in CueColor::ALL {
            let [r, g, b] = color.rgb();
            let label = RichText::new(color.label()).color(Color32::from_rgb(r, g, b));
            if ui.radio(c.color == Some(color), label).clicked() {
                actions.push(Action::SetColor(c.id, Some(color)));
                ui.close();
            }
        }
        if ui
            .add_enabled(c.color.is_some(), egui::Button::new("None"))
            .clicked()
        {
            actions.push(Action::SetColor(c.id, None));
            ui.close();
        }
    });
    if ui.button(if c.armed { "Disarm" } else { "Arm" }).clicked() {
        actions.push(Action::SetArmed(c.id, !c.armed));
        ui.close();
    }
    let r = ui
        .button(if c.flagged { "Unflag" } else { "Flag" })
        .on_hover_text("Mark it to come back to (Ctrl+Shift+F); Ctrl+G steps to the next flagged");
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("menu_flag"), r.rect));
    if r.clicked() {
        actions.push(Action::SetFlagged(c.id, !c.flagged));
        ui.close();
    }
    // Several cues picked: group them, or move them into a group, together.
    let many = picked.len() > 1 && picked.contains(&c.id) && !matches!(c.kind, CueKind::Group(_));
    if many {
        if ui
            .button(format!("Group the {} selected cues", picked.len()))
            .clicked()
        {
            actions.push(Action::GroupCue(c.id));
            ui.close();
        }
        if !groups.is_empty() {
            ui.menu_button(format!("Move {} cues into group", picked.len()), |ui| {
                for (gid, label) in groups {
                    if ui.button(label).clicked() {
                        actions.push(Action::MoveIntoGroup(c.id, *gid));
                        ui.close();
                    }
                }
            });
        }
    } else {
        match (&c.kind, c.parent) {
            (CueKind::Group(_), _) => {
                if ui.button("Ungroup").clicked() {
                    actions.push(Action::Ungroup(c.id));
                    ui.close();
                }
            }
            (_, Some(_)) => {
                if ui.button("Move out of group").clicked() {
                    actions.push(Action::MoveOutOfGroup(c.id));
                    ui.close();
                }
            }
            (_, None) => {
                if ui.button("Wrap in group").clicked() {
                    actions.push(Action::GroupCue(c.id));
                    ui.close();
                }
                if !groups.is_empty() {
                    ui.menu_button("Move into group", |ui| {
                        for (gid, label) in groups {
                            if ui.button(label).clicked() {
                                actions.push(Action::MoveIntoGroup(c.id, *gid));
                                ui.close();
                            }
                        }
                    });
                }
            }
        }
    }
    ui.separator();
    if ui.button("Copy").clicked() {
        actions.push(Action::Copy);
        ui.close();
    }
    let r = ui.button("Copy properties").on_hover_text(
        "Its fades, levels, geometry, effects… to paste onto other cues (Ctrl+Alt+C)",
    );
    if r.clicked() {
        actions.push(Action::Inspector(inspector::Do::CopyProperties(Some(c.id))));
        // (So that Ctrl+Alt+V arrives: the window system sends a paste only
        // when the clipboard holds some text.)
        ui.ctx().copy_text("NewQ cue properties".to_string());
        ui.close();
    }
    let r = ui.button("Paste properties…").on_hover_text(
        "Choose which of the copied cue's properties to make in the selected cues (Ctrl+Alt+V)",
    );
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(egui::Id::new("menu_paste_properties"), r.rect));
    if r.clicked() {
        actions.push(Action::Inspector(inspector::Do::AskPasteProperties));
        ui.close();
    }
    if c.kind.plays_here() {
        let r = ui
            .button("Make this cue the template for its kind")
            .on_hover_text(format!(
                "New {} cues start with its settings ({})",
                c.kind.cue_type().label().to_lowercase(),
                settings::TEMPLATES.path()
            ));
        #[cfg(test)]
        ui.data_mut(|d| d.insert_temp(egui::Id::new("menu_make_template"), r.rect));
        if r.clicked() {
            actions.push(Action::Inspector(inspector::Do::MakeTemplate(c.id)));
            ui.close();
        }
    }
    if ui.button("Paste after this").clicked() {
        actions.push(Action::Select(c.id));
        actions.push(Action::Paste);
        ui.close();
    }
    if ui.button("Duplicate").clicked() {
        actions.push(Action::Duplicate);
        ui.close();
    }
    if ui.button("Delete").clicked() {
        actions.push(Action::Delete);
        ui.close();
    }
}

fn active_panel(
    ui: &mut Ui,
    show: &Show,
    engine: &Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    ui.heading("Active");
    if !engine.is_active() {
        ui.label(RichText::new("Nothing playing").weak());
    }
    for p in &engine.pending {
        let name = show.cue(p.cue_id).map(cue_label).unwrap_or_default();
        if p.reading.is_some() {
            ui.label(format!("{name}: reading its file…"));
        } else {
            ui.label(format!("{name}: pre-wait {}", fmt_time(p.remaining)));
        }
    }
    // Every cue whose bar can be moved: where it is and how long it is.
    let scrubbable: Vec<(u64, f64, f64)> = engine
        .active
        .iter()
        .filter_map(|a| Some((a.instance, a.bar_position(), a.scrub_length(show)?)))
        .collect();
    let now = ui.input(|i| i.time);
    st.scrubs
        .retain(|inst, _| engine.active.iter().any(|a| a.instance == *inst));
    settle_wheel_scrubs(st, now, actions);
    for a in engine.active.iter().rev() {
        let mut name = show
            .cue(a.cue_id)
            .map(cue_label)
            .unwrap_or_else(|| "(deleted cue)".into());
        if a.is_matte() {
            let t = show
                .cue(a.cue_id)
                .and_then(|c| c.kind.media())
                .map_or("dip", |m| m.transition.label());
            name = format!("{name}  ({})", t.to_lowercase());
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button("Stop")
                    .on_hover_text("Stop immediately")
                    .clicked()
                {
                    actions.push(Action::StopInstance(a.instance, 0.0));
                }
                if ui
                    .small_button("Fade out")
                    .on_hover_text("Fade out with the cue's own fade-out time, then stop")
                    .clicked()
                {
                    actions.push(Action::FadeOutInstance(a.instance));
                }
            });
        });
        // A timeline clip whose end the clock keeps is shown on that clock.
        let (elapsed, duration) = a.panel_times(show);
        // Where it is at the left, what is left at the right, over the bar.
        let (left, mut right) = match duration {
            Some(d) => (
                format!("{} / {}", fmt_time(elapsed), fmt_time(d)),
                format!("-{}", fmt_time((d - elapsed).max(0.0))),
            ),
            None => match (a.pass_len, a.pass_number()) {
                // A loop that never ends: where it is in this pass.
                (Some(len), Some(n)) => (
                    format!("{} / {}", fmt_time(a.bar_position()), fmt_time(len)),
                    format!("loop {n} · {} in all", fmt_time(a.elapsed)),
                ),
                // Slices with one going round until devamped: which slice and pass.
                _ => match a.slice_place() {
                    Some(p) => (
                        format!(
                            "{} · slice {} pass {}",
                            fmt_time(elapsed),
                            p.slice + 1,
                            p.pass + 1
                        ),
                        "until devamped".to_string(),
                    ),
                    None => (fmt_time(elapsed), "∞".to_string()),
                },
            },
        };
        let left = if a.started {
            left
        } else {
            right.clear();
            "loading…".into()
        };
        if a.started && a.held {
            right = format!("holding · {right}");
        } else if a.started && a.stopping {
            right = format!("fading out · {right}");
        }
        let text = BarText { left, right };
        let fill = if a.stopping { PREWAIT } else { PLAYING };
        match a.scrub_length(show).filter(|_| !a.on_the_clock(show)) {
            Some(length) => progress_scrubber(ui, a, length, text, fill, &scrubbable, st, actions),
            None => {
                let frac = duration.map_or(1.0, |d| (elapsed / d.max(1e-6)).clamp(0.0, 1.0));
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), BAR_TEXT_H + BAR_H),
                    Sense::hover(),
                );
                paint_bar(ui, rect, frac as f32, fill, &text);
            }
        }
        ui.add_space(theme::space::M);
    }
    stage_edit::active_screens(ui, show, st, actions);
}

/// Ask a cue to jump to `pos`, not more often than `SCRUB_EVERY` while it
/// is being moved; the last position is always asked for when it stops.
fn scrub_to(
    st: &mut UiState,
    now: f64,
    instance: u64,
    pos: f64,
    moving: bool,
    actions: &mut Vec<Action>,
) {
    let s = st.scrubs.entry(instance).or_insert(Scrub {
        pos,
        moving,
        sent_pos: f64::NAN,
        sent: f64::NEG_INFINITY,
        released: now,
    });
    s.pos = pos;
    s.moving = moving;
    s.released = now;
    if !moving || now - s.sent >= SCRUB_EVERY {
        if s.sent_pos != pos {
            actions.push(Action::Seek(instance, pos));
        }
        s.sent_pos = pos;
        s.sent = now;
    }
}

/// Make the jump for good for bars the wheel has stopped moving.
fn settle_wheel_scrubs(st: &mut UiState, now: f64, actions: &mut Vec<Action>) {
    for (instance, s) in st.scrubs.iter_mut() {
        if s.moving && !st.group_drag.is_some() && now - s.released >= SCRUB_WHEEL_REST {
            s.moving = false;
            s.released = now;
            if s.sent_pos != s.pos {
                actions.push(Action::Seek(*instance, s.pos));
                s.sent_pos = s.pos;
                s.sent = now;
            }
        }
    }
}

/// A playing cue's progress bar, which is also its scrubber: click or drag
/// it to jump to that point; scroll over it to move by the wheel. With
/// Shift held, dragging or scrolling moves every cue that can be scrubbed by
/// the same amount instead.
#[allow(clippy::too_many_arguments)]
fn progress_scrubber(
    ui: &mut Ui,
    a: &ActiveCue,
    length: f64,
    text: BarText,
    fill: Color32,
    scrubbable: &[(u64, f64, f64)],
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    let now = ui.input(|i| i.time);
    // The words above the bar and the bar under them: all of it moves the cue.
    let (rect, bar) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), BAR_TEXT_H + BAR_H),
        Sense::click_and_drag(),
    );
    // Stay where it was moved to until the cue has caught up.
    let held = st
        .scrubs
        .get(&a.instance)
        .copied()
        .filter(|s| s.moving || a.seeking() || now - s.released < SCRUB_HOLD);
    if held.is_none() {
        st.scrubs.remove(&a.instance);
    }
    let shown = within(held.map_or(a.bar_position(), |s| s.pos), 0.0, length);
    let shift = ui.input(|i| i.modifiers.shift);
    let at = |x: f32| {
        within(
            ((x - rect.left()) / rect.width().max(1.0)) as f64 * length,
            0.0,
            length,
        )
    };

    // Moving it with the pointer.
    if bar.drag_started() || (bar.clicked() && !bar.dragged()) {
        // Where it was pressed, not where the pointer is when the drag is
        // recognised, a few pixels on.
        let from = ui
            .input(|i| i.pointer.press_origin())
            .or_else(|| bar.interact_pointer_pos())
            .map_or(shown, |p| at(p.x));
        st.group_drag = shift.then(|| GroupDrag {
            anchor: a.instance,
            from,
            starts: scrubbable
                .iter()
                .map(|(i, elapsed, _)| (*i, st.scrubs.get(i).map_or(*elapsed, |s| s.pos)))
                .collect(),
        });
    }
    if (bar.dragged() || bar.clicked())
        && let Some(p) = bar.interact_pointer_pos()
    {
        let pos = at(p.x);
        let moving = bar.dragged();
        match &st.group_drag {
            Some(g) if g.anchor == a.instance => {
                let delta = pos - g.from;
                let moves: Vec<(u64, f64)> = scrubbable
                    .iter()
                    .filter_map(|(i, _, len)| {
                        Some((*i, within(g.starts.get(i)? + delta, 0.0, *len)))
                    })
                    .collect();
                for (i, to) in moves {
                    scrub_to(st, now, i, to, moving, actions);
                }
            }
            _ => scrub_to(st, now, a.instance, pos, moving, actions),
        }
    }
    if bar.drag_stopped() || bar.clicked() {
        st.group_drag = None;
        for (instance, s) in st.scrubs.iter_mut() {
            s.moving = false;
            s.released = now;
            if s.sent_pos != s.pos {
                actions.push(Action::Seek(*instance, s.pos));
                s.sent_pos = s.pos;
                s.sent = now;
            }
        }
    }

    // Moving it with the wheel (Shift often turns the wheel sideways, so both
    // directions count).
    if bar.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta);
        let amount = (scroll.x + scroll.y) as f64;
        if amount != 0.0 {
            // The panel's own scrolling shouldn't also move.
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            let delta = amount * SCRUB_PER_POINT;
            let targets: Vec<(u64, f64, f64)> = if shift {
                scrubbable.to_vec()
            } else {
                vec![(a.instance, a.bar_position(), length)]
            };
            for (i, elapsed, len) in targets {
                let from = st.scrubs.get(&i).map_or(elapsed, |s| s.pos);
                scrub_to(st, now, i, within(from + delta, 0.0, len), true, actions);
            }
        }
    }
    if st.scrubs.values().any(|s| s.moving) {
        ui.ctx().request_repaint();
    }

    // Drawn last, so it shows where it was moved to.
    let shown = st.scrubs.get(&a.instance).map_or(shown, |s| s.pos);
    let frac = (shown / length.max(1e-6)).clamp(0.0, 1.0) as f32;
    let text = if held.is_some() {
        BarText {
            left: format!("{} / {}", fmt_time(shown), fmt_time(length)),
            right: format!("-{}", fmt_time((length - shown).max(0.0))),
        }
    } else {
        text
    };
    paint_bar(ui, rect, frac, fill, &text);
    if bar.hovered() || bar.dragged() {
        // Where a click would take it.
        if let Some(p) = bar.hover_pos() {
            let bar_rect = bar_part(rect);
            ui.painter().vline(
                within(p.x, bar_rect.left(), bar_rect.right()),
                bar_rect.expand2(Vec2::new(0.0, 2.0)).y_range(),
                Stroke::new(1.0, theme::TEXT_WEAK),
            );
        }
    }
    bar.on_hover_text(
        "Drag or click to jump to a point. Scroll to move. Hold Shift to move every cue that \
         can be moved by the same amount.",
    );
}

/// The words over a playing cue's bar: where it is (left) and what is left (right).
struct BarText {
    left: String,
    right: String,
}

/// The height of the words over a playing cue's bar, and of the bar.
const BAR_TEXT_H: f32 = 17.0;
const BAR_H: f32 = 8.0;

/// The bar itself, under its words.
fn bar_part(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAR_H), rect.max)
}

/// A playing cue's bar: its words on a line of their own over a slim bar, so
/// the line where it is never runs through them.
fn paint_bar(ui: &Ui, rect: egui::Rect, frac: f32, fill: Color32, text: &BarText) {
    let painter = ui.painter();
    let bar = bar_part(rect);
    let radius = CornerRadius::same(theme::radius::SMALL);
    painter.rect_filled(bar, radius, theme::INSET);
    let frac = frac.clamp(0.0, 1.0);
    painter.rect_filled(
        egui::Rect::from_min_size(bar.min, Vec2::new(bar.width() * frac, bar.height())),
        radius,
        fill,
    );
    let x = bar.left() + bar.width() * frac;
    painter.line_segment(
        [pos2(x, bar.top() - 1.0), pos2(x, bar.bottom() + 1.0)],
        Stroke::new(2.0, theme::TEXT_STRONG),
    );
    let font = egui::FontId::proportional(theme::size::CAPTION + 1.0);
    let y = rect.top() + BAR_TEXT_H / 2.0 - 1.0;
    let right = theme::one_line(
        ui,
        text.right.clone(),
        font.clone(),
        theme::TEXT,
        rect.width() * 0.5,
    );
    let right_w = right.size().x;
    painter.galley(
        pos2(rect.right() - right_w, y - right.size().y / 2.0),
        right,
        theme::TEXT,
    );
    let left = theme::one_line(
        ui,
        text.left.clone(),
        font,
        theme::TEXT_STRONG,
        (rect.width() - right_w - theme::space::M).max(10.0),
    );
    painter.galley(
        pos2(rect.left(), y - left.size().y / 2.0),
        left,
        theme::TEXT_STRONG,
    );
}

/// Which of `previews` the main window shows: the output whose corners are
/// being edited, else the one chosen, else the first.
fn preview_index(
    previews: &[PreviewOutput],
    chosen: Option<OutputId>,
    editing: Option<OutputId>,
) -> Option<usize> {
    let find = |id: Option<OutputId>| id.and_then(|id| previews.iter().position(|p| p.id == id));
    find(editing)
        .or(find(chosen))
        .or(if previews.is_empty() { None } else { Some(0) })
}

/// A live preview of one output. With several outputs, a menu picks which is shown. For an
/// output with no display of its own, this is where it is shown.
/// What the Preview pane says about how fast `id` is being drawn: the rate of
/// the window on its display if it has one, else the main window's own.
pub fn fps_reading(st: &UiState, id: OutputId) -> Option<String> {
    if let Some(f) = st.output_fps.get(&id) {
        return Some(format!("{} on the display", crate::fps::text(*f)));
    }
    st.preview_fps
        .filter(|(_, at)| at.elapsed() < crate::fps::FRESH)
        .map(|(f, _)| format!("{} in this window", crate::fps::text(f)))
}

/// The Preview header's quiet word for how fast `id` is drawn ("57 fps", or
/// "Idle"), and the whole of it for the hover.
fn fps_words(st: &UiState, id: OutputId) -> (String, String) {
    match fps_reading(st, id) {
        Some(whole) => {
            let short = whole
                .trim_end_matches(" on the display")
                .trim_end_matches(" in this window")
                .to_string();
            (short, whole)
        }
        None => (
            "Idle".into(),
            "Not drawing now: nothing has changed to draw".into(),
        ),
    }
}

/// `fill`: the pane is the preview's own, so the picture takes the height
/// left in sight; else (a column with more below) its own height.
/// Where an output is also shown, in words.
fn route_words(st: &UiState, id: OutputId) -> String {
    match st.routes.get(&id) {
        Some(OutputRoute::Display(name)) => format!("also fullscreen on {name}"),
        Some(OutputRoute::SubDisplay { name, display }) => {
            format!("also on {name} ({display})")
        }
        _ => "main window only".to_string(),
    }
}

/// The narrowest a tile of the multiview is made: a narrower pane gets fewer columns.
const MULTIVIEW_MIN_TILE: f32 = 190.0;
/// The space between the multiview's tiles.
const MULTIVIEW_GAP: f32 = 8.0;

/// How many columns `n` tiles take in a pane `width` wide: as square as the width allows.
fn multiview_columns(n: usize, width: f32, gap: f32) -> usize {
    let fit = (((width + gap) / (MULTIVIEW_MIN_TILE + gap))
        .floor()
        .max(1.0)) as usize;
    let square = (n as f32).sqrt().ceil() as usize;
    square.clamp(1, fit)
}

/// The multiview's header: how many displays, and which are shown when there are more
/// than it has tiles for.
fn multiview_count(n: usize) -> String {
    let most = crate::gpu::MULTI_SLOTS;
    if n > most {
        format!("the first {most} of {n} displays")
    } else {
        format!("{n} displays")
    }
}

impl UiState {
    /// May preview `id` draw now, and how big (`preview_pace`)? Every preview,
    /// of whatever kind, asks this each frame it would draw.
    pub(crate) fn preview_budget(
        &self,
        id: crate::preview_pace::PreviewId,
    ) -> crate::preview_pace::PreviewBudget {
        self.preview_governor
            .ask(id, std::time::Instant::now(), self.prefs.preview_limits())
    }

    /// Note which Preview panes are showing, and let go of what the ones that
    /// have gone had (their settings, the governor's times, their 3D views'
    /// state, the Layout window they opened): a pane opened later with the
    /// same number starts afresh. Each frame of the main window, before the
    /// dock is drawn: a tab's close button closes a pane by itself.
    pub(crate) fn note_preview_panes(&mut self) {
        self.layout.forget_closed_previews();
        let open = self.layout.preview_panes();
        let kept = |h: u8| h >= crate::dock::PANE_INSTANCES || open.contains(&h);
        self.preview_governor.retain_hosts(kept);
        self.preview_stage.retain(|h, _| kept(*h));
        self.preview_edit.retain_hosts(kept);
        if self.multiview_editor.is_some_and(|h| !kept(h)) {
            self.multiview_editor = None;
        }
        let dock_drawn = !self.prefs.new_layout && !timeline::workspace::replaces_panes(self);
        self.preview_panes_seen = open
            .iter()
            .copied()
            .filter(|n| {
                let pane = Pane::Preview(*n);
                self.layout.is_popped_out(pane) || (dock_drawn && self.layout.in_front(pane))
            })
            .collect();
        self.preview_panes_open = open;
    }
}

/// While this computer's previews are off (`settings::PREVIEWS`): one
/// line saying so in place of the picture, with a button that turns them back
/// on. True while they are off (the caller draws nothing more).
pub(crate) fn previews_off_line(ui: &mut Ui, st: &mut UiState) -> bool {
    if !st.prefs.previews_off {
        return false;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(crate::preview_pace::OFF_WORDS).weak());
        if ui
            .button("Turn previews on")
            .on_hover_text(format!(
                "Also in {}. The displays are not affected either way.",
                settings::PREVIEWS.path()
            ))
            .clicked()
        {
            st.prefs.previews_off = false;
            if let Some(dir) = &st.layout_dir
                && let Err(e) = st.prefs.save(dir)
            {
                log::warn!("could not save the settings of this computer: {e}");
            }
        }
    });
    true
}

/// How compositor preview `id` draws now, showing `shows` (an output's id):
/// None at full rate (straight into the window every frame), else less often,
/// smaller or held (`render::Pace`).
pub(crate) fn preview_pace(
    st: &UiState,
    id: crate::preview_pace::PreviewId,
    shows: u64,
) -> Option<crate::render::Pace> {
    crate::render::Pace::of(st.preview_budget(id), shows)
}

/// What a tile of the multiview is dragged as: its place.
#[derive(Clone, Copy, Debug)]
struct TileDrag(usize);

/// A change to the multiview a tile asked for (by dragging or its menu).
#[derive(Clone, Copy, Debug, PartialEq)]
enum TileEdit {
    Swap(usize, usize),
    Assign(usize, Option<OutputId>),
}

/// Whether the multiview's arrangement may be changed here: it is part of the
/// show, so not in show mode (on a network's primary an edit would send the show
/// again mid-performance), nor on a computer that follows a primary, nor in a
/// test's copy of the show.
fn multiview_editable(st: &UiState) -> bool {
    !st.show_mode && !network::locked(st) && !st.test_locked
}

/// The outputs a tile can show, and Empty. What was picked, if anything.
fn tile_menu(
    ui: &mut Ui,
    current: Option<OutputId>,
    outputs: &[PreviewOutput],
    labels: &HashMap<OutputId, String>,
) -> Option<Option<OutputId>> {
    let mut pick = None;
    for p in outputs {
        let name = labels.get(&p.id).unwrap_or(&p.name);
        if ui.selectable_label(current == Some(p.id), name).clicked() {
            pick = Some(Some(p.id));
        }
    }
    ui.separator();
    if ui.selectable_label(current.is_none(), "Empty").clicked() {
        pick = Some(None);
    }
    if pick.is_some() {
        ui.close();
    }
    pick
}

/// The picture area of tile `i` as something to drag onto another tile (which
/// swaps them) and to right-click for what it shows.
fn tile_interact(
    ui: &mut Ui,
    cell: egui::Rect,
    i: usize,
    current: Option<OutputId>,
    st: &UiState,
    edits: &mut Vec<TileEdit>,
) {
    if !multiview_editable(st) {
        return;
    }
    let r = ui
        .interact(
            cell,
            ui.id().with(("multiview_tile", i)),
            Sense::click_and_drag(),
        )
        .on_hover_text("Drag onto another tile to swap them; right-click to choose what it shows");
    r.dnd_set_drag_payload(TileDrag(i));
    if let Some(from) = r.dnd_hover_payload::<TileDrag>()
        && from.0 != i
    {
        ui.painter().rect_stroke(
            cell,
            0.0,
            egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(from) = r.dnd_release_payload::<TileDrag>()
        && from.0 != i
    {
        edits.push(TileEdit::Swap(from.0, i));
    }
    r.context_menu(|ui| {
        if let Some(pick) = tile_menu(ui, current, &st.previews, &st.display_labels) {
            edits.push(TileEdit::Assign(i, pick));
        }
    });
}

/// Paint `e`'s live picture fitted in `bars` (black round it) through tile `n`'s slot
/// of preview host `host`.
fn paint_tile(
    ui: &mut Ui,
    e: &PreviewOutput,
    bars: egui::Rect,
    (host, n): (u8, usize),
    pace: Option<crate::render::Pace>,
) -> egui::Rect {
    let rect = preview::fit_picture(e.canvas, bars);
    ui.painter().rect_filled(bars, 0.0, Color32::BLACK);
    preview::outline(ui, rect, bars);
    ui.painter().add(preview::callback(
        rect,
        OutputPreview {
            groups: vec![OutputGroup {
                layers: e.layers.clone(),
                geometry: Geometry {
                    canvas: e.picture,
                    warp: e.warp,
                    pin: e.warp,
                    mesh: e.mesh.clone(),
                    slice: e.slice,
                },
            }],
            slot: Slot::tile(host, n as u8),
            pace,
        },
    ));
    rect
}

/// A tile's name line: the output's name (strong) and how fast it draws.
fn tile_head(ui: &Ui, st: &UiState, name: &str, id: Option<OutputId>) -> egui::text::LayoutJob {
    let mut head = egui::text::LayoutJob::default();
    RichText::new(name).strong().append_to(
        &mut head,
        ui.style(),
        egui::FontSelection::Default,
        egui::Align::Center,
    );
    if let Some(reading) = id.and_then(|id| fps_reading(st, id)) {
        RichText::new(format!("  {reading}"))
            .weak()
            .small()
            .append_to(
                &mut head,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
    }
    head
}

/// The multiview: the layout the show has (`multiview_layout`), else every output
/// in an automatic grid (`multiview_auto`). Dragging a tile onto another, or a
/// tile's menu, changes the layout; on the automatic grid that first makes a
/// layout of it.
fn multiview_grid(ui: &mut Ui, show: &mut Show, st: &mut UiState, host: u8) {
    let mut edits = Vec::new();
    match show.multiview.clone() {
        Some(layout) => multiview_layout(ui, &layout, st, &mut edits, host),
        None => multiview_auto(ui, st, &mut edits, host),
    }
    if !edits.is_empty() {
        let ids: Vec<OutputId> = st.previews.iter().map(|p| p.id).collect();
        let layout = show
            .multiview
            .get_or_insert_with(|| crate::multiview::Layout::from_auto(&ids));
        for e in edits {
            match e {
                TileEdit::Swap(a, b) => layout.swap(a, b),
                TileEdit::Assign(i, o) => layout.assign(i, o),
            }
        }
    }
}

/// Every output's live picture in a grid, each under its name, in the display's own shape
/// (black bars in the rest of its cell, as the single preview has). Each tile draws in a slot
/// of its own, since the tiles are drawn in the same frame at different sizes; past
/// `MULTI_SLOTS` outputs, the rest aren't shown.
fn multiview_auto(ui: &mut Ui, st: &UiState, edits: &mut Vec<TileEdit>, host: u8) {
    let gap = MULTIVIEW_GAP;
    let tiles = &st.previews[..st.previews.len().min(crate::gpu::MULTI_SLOTS)];
    // Only the width in sight: egui squeezes a picture that runs out of the window.
    let width = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.cursor().min.x)
        .max(1.0);
    let cols = multiview_columns(tiles.len(), width, gap);
    let tile_w = ((width - gap * (cols as f32 - 1.0)) / cols as f32).max(1.0);
    #[cfg(test)]
    let mut drawn: Vec<(egui::Rect, egui::Rect)> = Vec::new();
    #[cfg(test)]
    let mut slots: Vec<(u8, Option<OutputId>)> = Vec::new();
    for (row, chunk) in tiles.chunks(cols).enumerate() {
        // One height for the row, so the names line up; a tall sub display is
        // previewed narrower, not taller.
        let cell_h = chunk
            .iter()
            .map(|e| preview::space_size(e.canvas, tile_w, f32::INFINITY, 0.75).y)
            .fold(1.0, f32::max);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (col, e) in chunk.iter().enumerate() {
                let number = row * cols + col;
                ui.allocate_ui_with_layout(
                    Vec2::new(tile_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(tile_w);
                        let head = tile_head(ui, st, &e.name, Some(e.id));
                        ui.add(egui::Label::new(head).truncate());
                        let (bars, _) =
                            ui.allocate_exact_size(Vec2::new(tile_w, cell_h), Sense::hover());
                        let _rect = paint_tile(
                            ui,
                            e,
                            bars,
                            (host, number),
                            preview_pace(
                                st,
                                crate::preview_pace::PreviewId::Tile(host, number as u8),
                                e.id.0,
                            ),
                        );
                        tile_interact(ui, bars, number, Some(e.id), st, edits);
                        #[cfg(test)]
                        {
                            drawn.push((_rect, bars));
                            slots.push((number as u8, Some(e.id)));
                        }
                        ui.add(
                            egui::Label::new(RichText::new(route_words(st, e.id)).weak().small())
                                .truncate(),
                        );
                    },
                );
            }
        });
        ui.add_space(gap);
    }
    #[cfg(test)]
    ui.data_mut(|d| {
        d.insert_temp(test_key("multiview_tiles", host), drawn);
        d.insert_temp(test_key("multiview_slots", host), slots);
    });
}

/// The multiview as the show arranges it: `multiview::arrange` places the tiles,
/// each shows its output (or is empty: none chosen, or the output has gone), and
/// each draws in the slot of its place, so one output may be in two tiles.
fn multiview_layout(
    ui: &mut Ui,
    layout: &crate::multiview::Layout,
    st: &UiState,
    edits: &mut Vec<TileEdit>,
    host: u8,
) {
    let find = |id: OutputId| st.previews.iter().find(|p| p.id == id);
    let shown = |i: usize| layout.tile(i, |id| find(id).is_some()).and_then(find);
    let clip = ui.clip_rect();
    let at = ui.cursor().min;
    let width = ui.available_width().min(clip.right() - at.x).max(1.0);
    let line = ui.text_style_height(&egui::TextStyle::Body) + 2.0;
    let room = crate::multiview::Room {
        origin: egui::Pos2::ZERO,
        width,
        visible: clip.bottom() - at.y,
        gap: MULTIVIEW_GAP,
        line,
    };
    let (tiles, height) = crate::multiview::arrange(layout.shape, room, |i| {
        shown(i).map_or((16, 9), |e| e.canvas)
    });
    let (area, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let editable = multiview_editable(st);
    #[cfg(test)]
    let mut drawn: Vec<(egui::Rect, egui::Rect)> = Vec::new();
    #[cfg(test)]
    let mut slots: Vec<(u8, Option<OutputId>)> = Vec::new();
    let shift = area.min.to_vec2();
    for (i, t) in tiles.iter().enumerate() {
        let (head, cell, foot) = (
            t.head.translate(shift),
            t.cell.translate(shift),
            t.foot.translate(shift),
        );
        let e = shown(i);
        let current = layout.tiles.get(i).copied().flatten();
        // The name; a menu of what the tile shows where it may be changed.
        let mut head_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(head)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        head_ui.set_clip_rect(head.intersect(clip));
        let name = e.map_or_else(|| format!("{} · empty", i + 1), |e| e.name.clone());
        let job = tile_head(&head_ui, st, &name, e.map(|e| e.id));
        if editable {
            head_ui
                .menu_button(job, |ui| {
                    if let Some(pick) = tile_menu(ui, current, &st.previews, &st.display_labels) {
                        edits.push(TileEdit::Assign(i, pick));
                    }
                })
                .response
                .on_hover_text("Choose what this tile shows");
        } else {
            head_ui.add(egui::Label::new(job).truncate());
        }
        match e {
            Some(e) => {
                let _rect = paint_tile(
                    ui,
                    e,
                    cell,
                    (host, i),
                    preview_pace(
                        st,
                        crate::preview_pace::PreviewId::Tile(host, i as u8),
                        e.id.0,
                    ),
                );
                #[cfg(test)]
                drawn.push((_rect, cell));
                ui.put(
                    foot,
                    egui::Label::new(RichText::new(route_words(st, e.id)).weak().small())
                        .truncate(),
                );
            }
            None => {
                ui.painter().rect_filled(cell, 0.0, Color32::from_gray(18));
                ui.painter().text(
                    cell.center(),
                    egui::Align2::CENTER_CENTER,
                    "Empty",
                    egui::FontId::proportional(12.0),
                    Color32::from_gray(110),
                );
                #[cfg(test)]
                drawn.push((egui::Rect::NOTHING, cell));
            }
        }
        #[cfg(test)]
        slots.push((i as u8, e.map(|e| e.id)));
        tile_interact(ui, cell, i, current, st, edits);
    }
    #[cfg(test)]
    ui.data_mut(|d| {
        d.insert_temp(test_key("multiview_tiles", host), drawn);
        d.insert_temp(test_key("multiview_slots", host), slots);
    });
}

/// The multiview's Layout window: the arrangement (automatic, a grid, one large
/// tile with small ones) and what each tile shows.
fn multiview_editor(ctx: &egui::Context, show: &mut Show, st: &mut UiState) {
    use crate::multiview::{Layout, Shape};
    let mut open = st.multiview_editor.is_some();
    let editable = multiview_editable(st);
    let ids: Vec<OutputId> = st.previews.iter().map(|p| p.id).collect();
    egui::Window::new("Multiview layout")
        .id(egui::Id::new("multiview_layout_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                ui.label(RichText::new("Arrangement").strong());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(show.multiview.is_none(), "Automatic")
                        .on_hover_text("Every display, in a grid that fits the pane")
                        .clicked()
                    {
                        show.multiview = None;
                    }
                    for s in Shape::CHOICES {
                        let on = show.multiview.as_ref().is_some_and(|l| l.shape == s);
                        if ui.selectable_label(on, s.label()).clicked() && !on {
                            show.multiview
                                .get_or_insert_with(|| Layout::from_auto(&ids))
                                .set_shape(s, &ids);
                        }
                    }
                });
                ui.add_space(6.0);
                match show.multiview.as_mut() {
                    None => {
                        settings::hint(
                            ui,
                            "Automatic shows every display in turn. Choose an arrangement to pick what each tile shows.",
                        );
                    }
                    Some(layout) => {
                        layout.tidy();
                        ui.label(RichText::new("Tiles").strong());
                        egui::Grid::new("multiview_tiles_grid")
                            .num_columns(2)
                            .spacing([12.0, 4.0])
                            .show(ui, |ui| {
                                for i in 0..layout.tiles.len() {
                                    let big = matches!(layout.shape, Shape::Big { .. }) && i == 0;
                                    ui.label(if big {
                                        "Large tile".to_string()
                                    } else {
                                        format!("Tile {}", i + 1)
                                    });
                                    let current = layout.tiles[i];
                                    let text = current
                                        .and_then(|id| st.previews.iter().find(|p| p.id == id))
                                        .map_or_else(|| "Empty".to_string(), |p| preview_label(st, p));
                                    egui::ComboBox::from_id_salt(("multiview_tile_pick", i))
                                        .selected_text(text)
                                        .width(180.0)
                                        .show_ui(ui, |ui| {
                                            if let Some(pick) =
                                                tile_menu(ui, current, &st.previews, &st.display_labels)
                                            {
                                                layout.assign(i, pick);
                                            }
                                        });
                                    ui.end_row();
                                }
                            });
                        ui.add_space(4.0);
                        settings::hint(
                            ui,
                            "Drag a tile onto another in the Preview to swap them; right-click a tile or click its name to choose what it shows. The layout is saved with the show.",
                        );
                    }
                }
            });
            if !editable {
                settings::hint(ui, "The layout is part of the show: it can't be changed in show mode, during a test or on a computer that follows another.");
            }
        });
    if !open {
        st.multiview_editor = None;
    }
}

/// Which preview host lines up corners while they are being edited: the first
/// Preview pane in sight, or, with none in the new interface, its Operator
/// view. Only that one shows the output being edited; the others keep their
/// own mode.
fn corner_host(st: &UiState) -> u8 {
    match st.preview_panes_seen.first() {
        Some(n) => *n,
        None if st.prefs.new_layout => crate::dock::OPERATOR_PREVIEW,
        None => 0,
    }
}

/// A key for what the tests read back of preview host `host`'s drawing.
#[cfg(test)]
fn test_key(name: &'static str, host: u8) -> egui::Id {
    egui::Id::new((name, host))
}

/// The mode a preview shows: Single, Multiview or 3D, as a segmented control.
/// `shown` is what it shows now (one output while corners are lined up here,
/// or when there is nothing for a multiview); a click sets `setting`.
fn preview_mode_switch(
    ui: &mut Ui,
    setting: &mut crate::dock::PreviewMode,
    shown: crate::dock::PreviewMode,
    can_multi: bool,
    editing: bool,
) -> Vec<egui::Rect> {
    use crate::dock::PreviewMode;
    let mut rects = Vec::new();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let last = PreviewMode::ALL.len() - 1;
        for (k, m) in PreviewMode::ALL.into_iter().enumerate() {
            let r = 4;
            let corners = egui::CornerRadius {
                nw: if k == 0 { r } else { 0 },
                sw: if k == 0 { r } else { 0 },
                ne: if k == last { r } else { 0 },
                se: if k == last { r } else { 0 },
            };
            let enabled = !editing && (m != PreviewMode::Multiview || can_multi);
            let r = ui
                .add_enabled(
                    enabled,
                    egui::Button::new(m.label())
                        .selected(shown == m)
                        .corner_radius(corners),
                )
                .on_hover_text(m.hint())
                .on_disabled_hover_text(if editing {
                    "Showing the display whose corners are being edited"
                } else {
                    "There is one display: a multiview shows several (or the show's layout)"
                });
            rects.push(r.rect);
            if r.clicked() {
                *setting = m;
            }
        }
    });
    rects
}

/// The Preview pane of host `host` (a pane's instance, or the Operator view's
/// `dock::OPERATOR_PREVIEW`), in its own mode (`dock::PreviewPane`): one
/// output, the multiview, or the 3D stage, chosen in its header.
fn output_previews(ui: &mut Ui, show: &mut Show, st: &mut UiState, fill: bool, host: u8) {
    use crate::dock::PreviewMode;
    let settings = st.layout.preview(host);
    let edits_here = corner_host(st) == host;
    let index = preview_index(
        &st.previews,
        settings.output,
        st.geometry_edit.filter(|_| edits_here),
    );
    let id = index.map(|i| st.previews[i].id);
    // Lining up corners: this host shows that output whatever its mode.
    let editing = edits_here && id.is_some() && st.geometry_edit == id;
    // Every output at once (or the show's layout), when there is more than one or a layout.
    let can_multi = st.previews.len() > 1 || show.multiview.is_some();
    let mode = match settings.mode {
        _ if editing => PreviewMode::Single,
        PreviewMode::Multiview if !can_multi => PreviewMode::Single,
        m => m,
    };
    let mut setting = settings.mode;
    let mut chosen = id;
    // Wrapped: a row wider than a narrow pane would widen the ui past it.
    ui.horizontal_wrapped(|ui| {
        let _switch = preview_mode_switch(ui, &mut setting, mode, can_multi, editing);
        let plus = ui
            .small_button("+")
            .on_hover_text("Open another preview, with its own mode and display");
        if plus.clicked() {
            st.want_new_preview = true;
        }
        #[cfg(test)]
        ui.data_mut(|d| {
            d.insert_temp(test_key("preview_switch", host), _switch);
            d.insert_temp(test_key("preview_plus", host), plus.rect);
        });
        if mode == PreviewMode::Stage {
            return;
        }
        ui.separator();
        let Some(i) = index else {
            ui.label(RichText::new("No display to preview").weak());
            return;
        };
        // In the multiview each tile says its own.
        if mode == PreviewMode::Single {
            let (short, detail) = fps_words(st, st.previews[i].id);
            ui.label(RichText::new(short).small().color(theme::TEXT_WEAK))
                .on_hover_text(format!(
                    "{detail}. How many pictures a second are being drawn: on the display's own \
                     window while it has one, otherwise in this window. {} can write it on the \
                     display's picture too.",
                    settings::PREVIEWS.path()
                ));
        }
        ui.separator();
        if mode == PreviewMode::Multiview {
            let open_here = st.multiview_editor == Some(host);
            if ui
                .add(egui::Button::new("Layout…").selected(open_here))
                .on_hover_text("How many tiles, how they are arranged and what each shows")
                .clicked()
            {
                st.multiview_editor = if open_here { None } else { Some(host) };
            }
            let count = match &show.multiview {
                Some(l) => l.shape.label(),
                None => multiview_count(st.previews.len()),
            };
            ui.label(RichText::new(count).strong());
        } else {
            if st.previews.len() > 1 {
                ui.add_enabled_ui(!editing, |ui| {
                    egui::ComboBox::from_id_salt(("preview_output", host))
                        .selected_text(RichText::new(preview_label(st, &st.previews[i])).strong())
                        .show_ui(ui, |ui| {
                            for p in &st.previews {
                                ui.selectable_value(&mut chosen, Some(p.id), preview_label(st, p));
                            }
                        })
                        .response
                        .on_hover_text("Which display to preview here")
                        .on_disabled_hover_text(
                            "Showing the display whose corners are being edited",
                        );
                });
            } else {
                ui.add(egui::Label::new(RichText::new(&st.previews[i].name).strong()).extend());
            }
            ui.add(
                egui::Label::new(
                    RichText::new(route_words(st, st.previews[i].id))
                        .weak()
                        .small(),
                )
                .extend(),
            );
        }
    });
    if chosen != id {
        st.layout.preview_mut(host).output = chosen;
    }
    if setting != settings.mode {
        st.layout.preview_mut(host).mode = setting;
    }
    if mode != PreviewMode::Multiview && st.multiview_editor == Some(host) {
        st.multiview_editor = None;
    }
    // Small, and only while the preview draws less than it would.
    let notice = (!st.prefs.previews_off)
        .then(|| st.preview_governor.notice(st.prefs.preview_limits()))
        .flatten();
    if let Some(text) = &notice {
        ui.label(RichText::new(text).weak().small()).on_hover_text(
            format!("The previews in this window are drawn less often and smaller while the displays need the room, and back up once they have been smooth for a while. The displays themselves are not affected. {}.", settings::PREVIEWS.path()),
        );
    }
    #[cfg(test)]
    ui.data_mut(|d| {
        d.insert_temp(test_key("preview_notice", host), notice);
        d.insert_temp(test_key("preview_mode", host), mode);
    });

    // Previews off: a line in place of the pictures (lining up corners still
    // shows the display it lines up; the 3D view says so itself).
    if mode != PreviewMode::Stage && !editing && previews_off_line(ui, st) {
        return;
    }
    if mode == PreviewMode::Stage {
        // Its own state, taken out while it draws (it is given the rest).
        let mut view = st.preview_stage.remove(&host).unwrap_or_default();
        stage_view::draw(
            ui,
            show,
            st,
            &mut view,
            crate::preview_pace::PreviewId::Stage(host),
        );
        st.preview_stage.insert(host, view);
        return;
    }
    let Some(i) = index else {
        return;
    };
    let id = st.previews[i].id;
    if mode == PreviewMode::Multiview {
        multiview_grid(ui, show, st, host);
        if st.multiview_editor == Some(host) {
            multiview_editor(ui.ctx(), show, st);
        }
        return;
    }

    let e = &st.previews[i];
    // Leave room around the screen to drag corners past its edges.
    let margin = if editing { 14.0 } else { 0.0 };
    // The display's own shape, as large as the pane in sight allows; tall sub
    // displays are previewed narrower, not taller.
    let tall = if editing { 1.2 } else { 0.75 };
    let space = if fill {
        preview::space(ui, e.canvas, margin, tall)
    } else {
        let width = ui
            .available_width()
            .min(ui.clip_rect().right() - ui.cursor().min.x);
        preview::space_size(e.canvas, width - 2.0 * margin, f32::INFINITY, tall)
    };
    let (outer, _) = ui.allocate_exact_size(space + Vec2::splat(2.0 * margin), Sense::hover());
    // Black bars beside or above and below the picture.
    let bars = outer.shrink(margin);
    let rect = preview::fit_picture(e.canvas, bars);
    #[cfg(test)]
    ui.data_mut(|d| d.insert_temp(test_key("preview_picture", host), rect));
    ui.painter().rect_filled(bars, 0.0, Color32::BLACK);
    // Zoomed and panned (`preview_edit`): drawn in `shown`, cut to the bars,
    // its paced picture still made at the fitted size (the governor's).
    let shown = if editing {
        rect
    } else {
        preview_edit::picture_rect(st, host, rect, ui.ctx().pixels_per_point())
    };
    if !editing && shown == rect {
        preview::outline(ui, rect, bars);
    }
    ui.painter_at(bars).add(preview::callback_sized(
        shown,
        rect,
        OutputPreview {
            groups: vec![OutputGroup {
                layers: e.layers.clone(),
                geometry: Geometry {
                    canvas: e.picture,
                    warp: e.warp,
                    pin: e.warp,
                    mesh: e.mesh.clone(),
                    slice: e.slice,
                },
            }],
            slot: Slot::single(host),
            pace: {
                // Asked whatever happens; lining up corners wants every frame.
                let pace = preview_pace(st, crate::preview_pace::PreviewId::Single(host), e.id.0);
                if editing { None } else { pace }
            },
        },
    ));
    if !editing {
        let on = preview_edit::OnDisplay {
            host,
            display: id,
            picture: e.picture,
            warp: e.warp,
            meshed: e.mesh.is_some(),
            bars,
            fit: rect,
        };
        preview_edit::overlay(ui, show, st, &on);
    }
    if editing && let Some(fine) = fine_tune_of(show, id) {
        // A mapped projector's display: its fine-tune's points.
        if let Some(mesh) = fine {
            mesh_handles(ui, rect, id, mesh, &st.handle_sel);
        }
    } else if editing && let Some(cfg) = show.outputs.iter_mut().find(|o| o.id == id) {
        match &mut cfg.mesh {
            Some(mesh) => mesh_handles(ui, rect, id, mesh, &st.handle_sel),
            None => corner_handles(ui, rect, id, &mut cfg.corners, &st.handle_sel),
        }
    }
    ui.add_space(8.0);
}

/// Draggable handles on the points of a mesh warp, with its lines drawn
/// through them as the picture will be bent. Hold Shift for fine moves.
/// Clicking a point selects it for the arrow keys.
fn mesh_handles(
    ui: &mut Ui,
    screen: egui::Rect,
    id: OutputId,
    mesh: &mut Mesh,
    sel: &Cell<Option<HandleSel>>,
) {
    let quad = Quad::Mesh(id);
    let to_screen =
        |c: [f32; 2]| screen.min + Vec2::new(c[0] * screen.width(), c[1] * screen.height());
    let painter = ui.painter().clone();
    painter.rect_stroke(
        screen,
        0.0,
        Stroke::new(1.0, Color32::from_gray(90)),
        egui::StrokeKind::Outside,
    );
    let scale = if ui.input(|i| i.modifiers.shift) {
        0.1
    } else {
        1.0
    };
    let range = quad.range();
    let (lo, hi) = (*range.start(), *range.end());
    // One place takes the mouse for every point (a 33 × 33 grid has 1089:
    // handles of their own would overlap, and the last made would win): a
    // press picks the nearest point within reach, which a drag then moves.
    // Ctrl-click (Cmd on a Mac) away from a point puts one exactly there.
    let reach = handle_reach(mesh, screen);
    let nearest = |mesh: &Mesh, pos: egui::Pos2| -> Option<usize> {
        mesh.points
            .iter()
            .enumerate()
            .map(|(k, p)| (k, to_screen(*p).distance(pos)))
            .filter(|(_, d)| *d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    };
    stage_edit::note_rect(ui, &format!("Mesh of display {}", id.0), screen);
    let area = ui.interact(
        screen.expand(reach),
        ui.id().with((quad, "points")),
        Sense::click_and_drag(),
    );
    let held_key = ui.id().with((quad, "held"));
    let pressed = ui.input(|i| i.pointer.primary_pressed());
    if pressed && area.hovered() {
        let k = ui
            .input(|i| i.pointer.press_origin())
            .and_then(|p| nearest(mesh, p));
        ui.data_mut(|d| d.insert_temp(held_key, k));
        match k {
            Some(k) => sel.set(Some(HandleSel {
                quad,
                corner: Some(k),
            })),
            None if sel.get().is_some_and(|s| s.quad == quad) => sel.set(None),
            None => {}
        }
    } else if pressed && sel.get().is_some_and(|s| s.quad == quad) {
        sel.set(None);
    }
    let held: Option<usize> = ui.data(|d| d.get_temp(held_key)).flatten();
    if area.clicked()
        && held.is_none()
        && ui.input(|i| i.modifiers.command || i.modifiers.ctrl)
        && let Some(pos) = area.interact_pointer_pos()
    {
        let p = [
            (pos.x - screen.min.x) / screen.width(),
            (pos.y - screen.min.y) / screen.height(),
        ];
        if let Some(k) = mesh.insert_point_at(p) {
            sel.set(Some(HandleSel {
                quad,
                corner: Some(k),
            }));
            return;
        }
    }
    if let Some(k) = held.filter(|k| *k < mesh.points.len())
        && (area.dragged() || area.drag_stopped())
    {
        let d = drag_moved(ui, &area) * scale;
        let c = &mut mesh.points[k];
        c[0] = within(c[0] + d.x / screen.width(), lo, hi);
        c[1] = within(c[1] + d.y / screen.height(), lo, hi);
    }
    if area.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
        ui.data_mut(|d| d.remove::<Option<usize>>(held_key));
    }
    let hover = area.hover_pos().and_then(|p| nearest(mesh, p));
    let cols = mesh.cols();
    if let Some(k) = hover.or(held) {
        area.on_hover_text(format!(
            "Column {}, row {}: drag to move (Shift = fine). Click, then the arrow keys \
             move it 1 px (Shift = 5 px).",
            k % cols + 1,
            k / cols + 1
        ));
    }
    let hits: Vec<bool> = (0..mesh.points.len())
        .map(|k| hover == Some(k) || held == Some(k))
        .collect();
    let selected = sel.get().filter(|s| s.quad == quad).and_then(|s| s.corner);
    // The lines of the grid as the picture is bent along them.
    // Enough steps that a line passes near every point it goes through.
    let steps = (2 * mesh.cols().max(mesh.rows())).max(32);
    let line = |at: &dyn Fn(f32) -> [f32; 2]| -> Vec<egui::Pos2> {
        (0..=steps)
            .map(|i| to_screen(at(i as f32 / steps as f32)))
            .collect()
    };
    let stroke = Stroke::new(1.0, PLAYHEAD.gamma_multiply(0.8));
    for &y in &mesh.ys {
        painter.add(egui::Shape::line(line(&|u| mesh.eval(u, y)), stroke));
    }
    for &x in &mesh.xs {
        painter.add(egui::Shape::line(line(&|v| mesh.eval(x, v)), stroke));
    }
    // Points drawn smaller where they crowd (a fine grid on a small preview).
    let dot = (reach * 0.5).clamp(1.5, 5.0);
    for (k, hit) in hits.iter().enumerate() {
        let pos = to_screen(mesh.points[k]);
        if selected == Some(k) {
            painter.circle(pos, dot + 3.0, PLAYHEAD, Stroke::new(2.0, Color32::WHITE));
        } else {
            painter.circle(
                pos,
                if *hit { dot + 2.0 } else { dot },
                if *hit {
                    PLAYHEAD
                } else {
                    Color32::from_black_alpha(160)
                },
                Stroke::new(2.0, PLAYHEAD),
            );
        }
    }
}

/// How near (in points) a press must be to a mesh point to take it: 10, or
/// less where the points crowd (half the least gap between neighbours on
/// `screen`), never under 3.
fn handle_reach(mesh: &Mesh, screen: egui::Rect) -> f32 {
    let (cols, rows) = (mesh.cols(), mesh.rows());
    let at = |c: usize, r: usize| {
        let p = mesh.point(c, r);
        egui::pos2(p[0] * screen.width(), p[1] * screen.height())
    };
    let mut least = f32::MAX;
    for r in 0..rows {
        for c in 0..cols {
            if c + 1 < cols {
                least = least.min(at(c, r).distance(at(c + 1, r)));
            }
            if r + 1 < rows {
                least = least.min(at(c, r).distance(at(c, r + 1)));
            }
        }
    }
    if least.is_finite() {
        (least * 0.5).clamp(3.0, 10.0)
    } else {
        10.0
    }
}

/// Draggable corner-pin handles over an output preview. Hold Shift for fine moves.
fn corner_handles(
    ui: &mut Ui,
    screen: egui::Rect,
    id: OutputId,
    corners: &mut Corners,
    sel: &Cell<Option<HandleSel>>,
) {
    quad_handles(ui, screen, Quad::Pin(id), corners, sel);
}

/// Draggable handles for a sub display's area over a picture of its
/// display: corners reshape it, dragging inside moves it.
fn area_handles(
    ui: &mut Ui,
    screen: egui::Rect,
    id: OutputId,
    area: &mut Corners,
    sel: &Cell<Option<HandleSel>>,
) {
    quad_handles(ui, screen, Quad::Area(id), area, sel);
}

/// Draggable handles on the four corners of a shape drawn over `screen`,
/// kept within its range. An area can also be dragged from inside. Hold Shift
/// for fine moves. Clicking a handle selects it for the arrow keys; clicking
/// anywhere else deselects it.
fn quad_handles(
    ui: &mut Ui,
    screen: egui::Rect,
    quad: Quad,
    corners: &mut Corners,
    sel: &Cell<Option<HandleSel>>,
) {
    let to_screen =
        |c: [f32; 2]| screen.min + Vec2::new(c[0] * screen.width(), c[1] * screen.height());
    let painter = ui.painter().clone();
    painter.rect_stroke(
        screen,
        0.0,
        Stroke::new(1.0, Color32::from_gray(90)),
        egui::StrokeKind::Outside,
    );
    let fine = ui.input(|i| i.modifiers.shift);
    let scale = if fine { 0.1 } else { 1.0 };
    let range = quad.range();
    let (lo, hi) = (*range.start(), *range.end());
    let mut pressed_on = None;
    // Registered before the corners, so the corner handles stay on top.
    if let Quad::Area(_) = quad {
        let [x, y, w, h] = corners.bounds();
        let body = egui::Rect::from_min_size(
            to_screen([x, y]),
            Vec2::new(w * screen.width(), h * screen.height()),
        );
        let resp = ui
            .interact(body, ui.id().with((quad, "body")), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Move)
            .on_hover_text(
                "Drag to move the area (Shift = fine). Click, then the arrow keys move it                  1 px (Shift = 5 px).",
            );
        if resp.is_pointer_button_down_on() {
            pressed_on = Some(None);
        }
        if resp.dragged() || resp.drag_stopped() {
            let d = drag_moved(ui, &resp) * scale;
            // (An area from an older show can be bigger than it may be now.)
            let dx = within(d.x / screen.width(), lo - x, hi - (x + w));
            let dy = within(d.y / screen.height(), lo - y, hi - (y + h));
            for c in &mut corners.0 {
                c[0] += dx;
                c[1] += dy;
            }
        }
    }
    let mut hits = [None; 4];
    for (i, hit) in hits.iter_mut().enumerate() {
        let pos = to_screen(corners.0[i]);
        let rect = egui::Rect::from_center_size(pos, Vec2::splat(22.0));
        let resp = ui
            .interact(rect, ui.id().with((quad, i)), Sense::click_and_drag())
            .on_hover_text(format!(
                "{}: drag to move (Shift = fine). Click, then the arrow keys move it 1 px                  (Shift = 5 px).",
                Corners::LABELS[i]
            ));
        if resp.is_pointer_button_down_on() {
            pressed_on = Some(Some(i));
        }
        if resp.dragged() || resp.drag_stopped() {
            let d = drag_moved(ui, &resp) * scale;
            let c = &mut corners.0[i];
            c[0] = (c[0] + d.x / screen.width()).clamp(lo, hi);
            c[1] = (c[1] + d.y / screen.height()).clamp(lo, hi);
        }
        *hit = Some(resp.hovered() || resp.dragged());
    }
    // Select what was pressed on; a press anywhere else deselects.
    if let Some(corner) = pressed_on {
        sel.set(Some(HandleSel { quad, corner }));
    } else if ui.input(|i| i.pointer.primary_pressed()) && sel.get().is_some_and(|s| s.quad == quad)
    {
        sel.set(None);
    }
    let selected = sel.get().filter(|s| s.quad == quad).map(|s| s.corner);

    let quad_color = if corners.is_convex() {
        PLAYHEAD
    } else {
        STOP_RED
    };
    let width = if selected == Some(None) { 3.0 } else { 1.5 };
    for i in 0..4 {
        painter.line_segment(
            [to_screen(corners.0[i]), to_screen(corners.0[(i + 1) % 4])],
            Stroke::new(width, quad_color),
        );
    }
    for (i, hit) in hits.iter().enumerate() {
        let pos = to_screen(corners.0[i]);
        let active = hit.unwrap_or(false);
        if selected == Some(Some(i)) {
            painter.circle(pos, 9.0, PLAYHEAD, Stroke::new(2.0, Color32::WHITE));
        } else {
            painter.circle(
                pos,
                if active { 8.0 } else { 6.0 },
                if active {
                    PLAYHEAD
                } else {
                    Color32::from_black_alpha(160)
                },
                Stroke::new(2.0, PLAYHEAD),
            );
        }
    }
}

/// How far a handle was dragged this frame. That includes the movement
/// before egui counted it as a drag, and on the frame it is let go, so the
/// handle ends up where the pointer did.
fn drag_moved(ui: &Ui, resp: &egui::Response) -> Vec2 {
    if resp.drag_stopped() {
        return ui.input(|i| i.pointer.delta());
    }
    if !resp.drag_started() {
        return resp.drag_delta();
    }
    ui.input(
        |i| match (i.pointer.press_origin(), i.pointer.interact_pos()) {
            (Some(from), Some(to)) => to - from,
            _ => resp.drag_delta(),
        },
    )
}

/// `v` kept from `lo` to `hi`, like `clamp`, for bounds worked out from a
/// show or a file: where `clamp` panics (the bounds the wrong way round, or
/// not numbers at all) this gives `lo`, or `v` itself if `lo` is no number.
fn within<T: PartialOrd + Copy>(v: T, lo: T, hi: T) -> T {
    if lo <= hi {
        if v < lo {
            lo
        } else if v > hi {
            hi
        } else {
            v
        }
    } else if lo.partial_cmp(&lo).is_some() {
        lo
    } else {
        v
    }
}

/// Move a point by `d` pixels of a `size`-pixel screen, stepping from the
/// nearest whole pixel, within `range`.
fn nudge_point(point: &mut [f32; 2], d: Vec2, size: (u32, u32), range: RangeInclusive<f32>) {
    let size = [size.0.max(1) as f32, size.1.max(1) as f32];
    let d = [d.x, d.y];
    for axis in (0..2).filter(|&a| d[a] != 0.0) {
        let moved = ((point[axis] * size[axis]).round() + d[axis]) / size[axis];
        point[axis] = moved.clamp(*range.start(), *range.end());
    }
}

/// Move one corner (or with `None`, the whole shape) by `d` pixels of a
/// `size`-pixel screen, stepping from the nearest whole pixel, within `range`.
fn nudge(
    corners: &mut Corners,
    corner: Option<usize>,
    d: Vec2,
    size: (u32, u32),
    range: RangeInclusive<f32>,
) {
    let size = [size.0.max(1) as f32, size.1.max(1) as f32];
    let (lo, hi) = (*range.start(), *range.end());
    let d = [d.x, d.y];
    let step = |v: f32, axis: usize| ((v * size[axis]).round() + d[axis]) / size[axis];
    for axis in (0..2).filter(|&a| d[a] != 0.0) {
        match corner {
            Some(i) => {
                let c = &mut corners.0[i][axis];
                *c = step(*c, axis).clamp(lo, hi);
            }
            None => {
                let b = corners.bounds();
                let (min, len) = (b[axis], b[axis + 2]);
                let delta = within(step(min, axis) - min, lo - min, hi - (min + len));
                for c in &mut corners.0 {
                    c[axis] += delta;
                }
            }
        }
    }
}

/// Pixel size of a sub display's display, assuming 1920×1080 while it isn't
/// connected.
fn sub_display_size(st: &UiState, id: OutputId) -> (u32, u32) {
    st.sub_monitors
        .get(&id)
        .and_then(|m| st.monitors.get(*m))
        .map_or((1920, 1080), |m| m.size)
}

/// The connected monitors as shows recognise them.
pub fn monitor_keys(monitors: &[MonitorInfo]) -> Vec<MonitorKey> {
    monitors
        .iter()
        .map(|m| MonitorKey {
            identity: m.title().to_string(),
            raw: m.name.clone(),
            hardware: m.hardware.clone(),
        })
        .collect()
}

/// What display `id` is called in every menu and list that offers displays
/// (mapping plan 4.3), so a new menu can't forget: "Cyc content (canvas)",
/// "Projector 1 (shows the stage's screens)", "Surtitles (on Main)" for a sub
/// display, else its name.
pub(crate) fn display_label(show: &Show, id: OutputId) -> String {
    let Some(o) = show.output(id) else {
        return String::new();
    };
    if show.mapped_projector(id).is_some() {
        format!("{} ({MAPPED_LABEL})", o.name)
    } else if show.is_canvas(id) {
        format!("{} (canvas)", o.name)
    } else {
        match show.display_of(o) {
            Some(d) if d.id != o.id => format!("{} (on {})", o.name, d.name),
            _ => o.name.clone(),
        }
    }
}

/// What a mapped projector's display shows, in a menu's label.
pub(crate) const MAPPED_LABEL: &str = "shows the stage's screens";

/// Why a mapped projector's display is greyed in a cue's Display menu, and
/// what a cue already sent to one is told.
pub(crate) const MAPPED_TAKES_NO_CUES: &str = "This display shows the stage's screens through its \
     projector, so cues sent to it aren't seen. Send the cue to a canvas: the display a screen \
     shows.";

/// Every display's `display_label`, by id (kept in `UiState::display_labels`
/// each frame, for the lists drawn from the previews).
fn display_labels(show: &Show) -> HashMap<OutputId, String> {
    show.outputs
        .iter()
        .map(|o| (o.id, display_label(show, o.id)))
        .collect()
}

/// A preview's name as the menus show it (`display_label`).
fn preview_label(st: &UiState, p: &PreviewOutput) -> String {
    st.display_labels
        .get(&p.id)
        .cloned()
        .unwrap_or_else(|| p.name.clone())
}

pub(crate) fn monitor_label(st: &UiState, i: usize) -> String {
    let m = &st.monitors[i];
    format!(
        "{}: {} ({}×{}{}){}",
        i + 1,
        m.title(),
        m.size.0,
        m.size.1,
        m.refresh_hz
            .map(|r| format!(" @ {r:.0} Hz"))
            .unwrap_or_default(),
        if m.primary { " primary" } else { "" }
    ) + if m.basic_driver {
        " ⚠ Windows' basic display driver: install the graphics driver"
    } else {
        ""
    }
}

/// Where the show's sound goes: named outputs on audio devices.
/// A thin bar for each channel of an output: its recent peak, red past 0 dB.
fn meter_bars(ui: &mut Ui, peaks: &[f32]) {
    if peaks.is_empty() {
        return;
    }
    let shown = peaks.len().min(64);
    let h = 10.0;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().min(shown as f32 * 14.0), h),
        egui::Sense::hover(),
    );
    let w = rect.width() / shown as f32;
    let painter = ui.painter_at(rect);
    let mut moving = false;
    for (i, p) in peaks.iter().take(shown).enumerate() {
        let x = rect.left() + i as f32 * w;
        let cell = egui::Rect::from_min_max(
            egui::pos2(x + 1.0, rect.top()),
            egui::pos2(x + w - 1.0, rect.bottom()),
        );
        painter.rect_filled(cell, 1.0, ui.visuals().extreme_bg_color);
        // A scale in dB so quiet sound still shows: -60 dB is empty, 0 is full.
        let db = 20.0 * p.max(1e-6).log10();
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        moving |= *p > 0.001;
        if level > 0.0 {
            let colour = if *p >= 1.0 { STOP_RED } else { GO_GREEN };
            let bar = egui::Rect::from_min_max(
                egui::pos2(cell.left(), cell.bottom() - cell.height() * level),
                cell.right_bottom(),
            );
            painter.rect_filled(bar, 1.0, colour);
        }
    }
    if moving {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn audio_panel(
    ui: &mut Ui,
    show: &mut Show,
    engine: &Engine,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("+ Add").clicked() {
                actions.push(Action::AddAudioOutput);
            }
        });
    });
    if show.audio_outputs.is_empty() {
        meter_bars(ui, &engine.audio.meters(None));
        ui.label(
            RichText::new(
                "All sound plays on the system's default device. Add an output to choose a \
                 device, or to send cues to different devices.",
            )
            .weak()
            .small(),
        );
        audio_buses::buses_section(ui, show, engine, actions);
        return;
    }
    let buses: Vec<(BusId, String)> = show
        .audio_buses
        .iter()
        .map(|b| (b.id, b.name.clone()))
        .collect();
    // The sounds placed in the room playing now, on each output's speakers
    // (as often as the preview governor lets the plans be drawn anew).
    let first_output = show.audio_outputs.first().map(|o| o.id);
    let sounds_on: Vec<(AudioOutputId, Vec<(String, crate::show::Place)>)> = show
        .audio_outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            !o.speakers.is_empty()
                && show.audio_buses.iter().any(|b| b.placed.is_some())
                && room_audio::plan_open(ui, o.id.0)
        })
        .map(|(n, o)| {
            let v = room_audio::live_sounds(ui, st, n as u32, || {
                show.audio_buses
                    .iter()
                    .filter(|b| b.placed.is_some() && b.output.or(first_output) == Some(o.id))
                    .flat_map(|b| engine.places_on(show, b.id))
                    .map(|(c, p)| {
                        let name = show
                            .cue(c)
                            .map_or_else(|| "?".to_string(), |c| c.number.clone());
                        (name, p)
                    })
                    .collect()
            });
            (o.id, v)
        })
        .collect();
    for (n, o) in show.audio_outputs.iter_mut().enumerate() {
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut o.name).desired_width(140.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Remove").clicked() {
                        actions.push(Action::RemoveAudioOutput(o.id));
                    }
                });
            });
            let shown = o.device.clone().unwrap_or_else(|| "System default".into());
            egui::ComboBox::from_id_salt(("audio_device", o.id.0))
                .width(ui.available_width() - 8.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut o.device, None, "System default");
                    for d in &st.audio_devices {
                        let label = if audio::is_dante(d) {
                            format!("{d}  (Dante)")
                        } else {
                            d.clone()
                        };
                        ui.selectable_value(&mut o.device, Some(d.clone()), label);
                    }
                });
            if st.net.is_primary() && (!st.net.computers().is_empty() || !o.computers.is_empty()) {
                plays_on(ui, o, st);
            }
            if engine.audio.is_elsewhere(Some(o.id)) {
                ui.label(
                    RichText::new("Plays on the other computers ticked, not on this one")
                        .weak()
                        .small(),
                );
                return;
            }
            match engine.audio.device_status(Some(o.id)) {
                Some(d) if d.error.is_none() => {
                    ui.label(
                        RichText::new(format!(
                            "{} channels · {} Hz{}",
                            d.channels,
                            d.sample_rate,
                            if o.device.as_deref().is_some_and(audio::is_dante) {
                                " · Dante: route channels in Dante Controller"
                            } else {
                                ""
                            }
                        ))
                        .color(GO_GREEN)
                        .small(),
                    );
                }
                Some(d) => {
                    ui.label(
                        RichText::new(format!("⚠ {}", d.error.unwrap_or_default()))
                            .color(STOP_RED)
                            .small(),
                    );
                }
                None => {
                    ui.label(RichText::new("Starting…").weak().small());
                }
            }
            meter_bars(ui, &engine.audio.meters(Some(o.id)));
            if let Some(d) = engine.audio.output_shared(o.id).map(|s| s.ducked_db())
                && d < -0.1
            {
                ui.label(RichText::new(format!("Ducked {d:.1} dB")).small());
            }
            let r = egui::CollapsingHeader::new(if o.processing.is_active() {
                "Processing •"
            } else {
                "Processing"
            })
            .id_salt(("output_processing", o.id.0))
            .show(ui, |ui| {
                audio_buses::processing_editor(
                    ui,
                    &format!("Audio {}", n + 1),
                    &mut o.processing,
                    &buses,
                    None,
                );
            });
            audio_buses::note_control(
                ui,
                &format!("Audio {} ▸ Processing", n + 1),
                &r.header_response,
            );
            let r = egui::CollapsingHeader::new(if o.speakers.is_empty() {
                "Speakers in the room".to_string()
            } else {
                format!("Speakers in the room • {}", o.speakers.len())
            })
            .id_salt(("output_speakers", o.id.0))
            .show(ui, |ui| {
                let channels = engine
                    .audio
                    .device_status(Some(o.id))
                    .map_or(crate::show::room::MAX_SPEAKERS, |d| usize::from(d.channels));
                let sounds = sounds_on
                    .iter()
                    .find(|(id, _)| *id == o.id)
                    .map(|(_, v)| v.as_slice())
                    .unwrap_or_default();
                room_audio::speakers_editor(
                    ui,
                    &format!("Audio {}", n + 1),
                    &mut o.speakers,
                    channels,
                    sounds,
                    o.id.0,
                );
            });
            audio_buses::note_control(
                ui,
                &format!("Audio {} ▸ Speakers", n + 1),
                &r.header_response,
            );
        });
    }
    audio_buses::buses_section(ui, show, engine, actions);
    ui.label(
        RichText::new("The first audio output is the default for cues that don't choose one.")
            .weak()
            .small(),
    );
    if !st.audio_devices.iter().any(|d| audio::is_dante(d)) {
        ui.label(
            RichText::new(
                "Dante: NewQ reaches a Dante network through an audio device, either Dante \
                 Virtual Soundcard running on this computer or an interface with Dante built \
                 in. None is connected now; when one is, it is listed here.",
            )
            .weak()
            .small(),
        );
    }
}

/// The monitors computer `c` of the show network reported, as shows know them.
fn remote_monitors(st: &UiState, c: NodeId) -> Option<&[crate::net::proto::MonitorReport]> {
    st.net
        .peer(c)
        .and_then(|p| p.status.as_ref())
        .map(|s| s.monitors.as_slice())
}

/// A display on another computer of the show network: which, and whether its
/// monitor is there.
fn remote_display_status(d: &OutputConfig, c: NodeId, st: &UiState) -> (String, Option<Color32>) {
    let who = st.net.name_of(c);
    let monitor = d.monitor.as_ref().map_or("", |r| r.name.as_str());
    let Some(p) = st.net.peer(c).filter(|p| p.online) else {
        return (
            format!("On {who}, which isn't connected now: shown in the main window here"),
            Some(STOP_RED),
        );
    };
    let Some(monitors) = remote_monitors(st, c) else {
        return (format!("On {}: waiting for its report", p.name), None);
    };
    let keys: Vec<MonitorKey> = monitors.iter().map(|m| m.key()).collect();
    match display_state(d.monitor.as_ref(), d.twins, &keys, None) {
        DisplayState::Connected(i) | DisplayState::OnMainWindowDisplay(i) => {
            let size = monitors[i].size;
            (
                format!("On {} · connected · {}×{}", p.name, size.0, size.1),
                Some(GO_GREEN),
            )
        }
        DisplayState::Missing => (
            format!("⚠ {monitor} isn't connected to {}", p.name),
            Some(STOP_RED),
        ),
        DisplayState::Unassigned => (format!("On {}: no monitor chosen", p.name), None),
    }
}

/// Which computers of the show network play an audio output (R10), and on
/// which of each one's devices.
fn plays_on(ui: &mut Ui, o: &mut AudioOutputConfig, st: &UiState) {
    let me = st.net.me.id;
    let mut ids: Vec<NodeId> = vec![me];
    ids.extend(st.net.computers().iter().map(|p| p.id));
    for c in &o.computers {
        if !ids.contains(c) {
            ids.push(*c);
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Plays on");
        for id in ids {
            let mut on = o.plays_on(id, me);
            let last = on && o.computers.len() <= 1;
            let name = if id == me {
                format!("{} (this computer)", st.net.name)
            } else {
                st.net.name_of(id)
            };
            let r = ui
                .add_enabled(!last, egui::Checkbox::new(&mut on, name))
                .on_disabled_hover_text("Sound has to play somewhere: tick another first.");
            #[cfg(test)]
            ui.data_mut(|data| {
                data.get_temp_mut_or_default::<Vec<(String, egui::Rect)>>(egui::Id::new("plays_on"))
                    .push((format!("{}:{id}", o.id.0), r.rect))
            });
            if r.changed() {
                o.set_plays_on(id, on, me);
            }
        }
    });
    for id in o.computers.clone().into_iter().filter(|c| *c != me) {
        let devices = st
            .net
            .peer(id)
            .and_then(|p| p.status.as_ref())
            .map(|s| s.audio_devices.clone())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(format!("On {}", st.net.name_of(id)));
            let shown = o
                .devices_on
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "System default".into());
            egui::ComboBox::from_id_salt(("audio_device_on", o.id.0, id.0))
                .width((ui.available_width() - 8.0).max(120.0))
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(!o.devices_on.contains_key(&id), "System default")
                        .clicked()
                    {
                        o.devices_on.remove(&id);
                    }
                    for d in &devices {
                        if ui
                            .selectable_label(o.devices_on.get(&id) == Some(d), d)
                            .clicked()
                        {
                            o.devices_on.insert(id, d.clone());
                        }
                    }
                });
        });
    }
}

/// What to tell the user about a display, from what it is attached to.
fn display_status(d: &OutputConfig, st: &UiState) -> (String, Option<Color32>) {
    if let Some(c) = d.computer.filter(|c| *c != st.net.me.id) {
        return remote_display_status(d, c, st);
    }
    let monitor = d.monitor.as_ref().map_or("", |r| r.name.as_str());
    match st.display_states.get(&d.id) {
        Some(DisplayState::Connected(i)) => {
            let size = st.monitors.get(*i).map_or((0, 0), |m| m.size);
            (format!("Connected · {}×{}", size.0, size.1), Some(GO_GREEN))
        }
        Some(DisplayState::Missing) => (
            format!(
                "⚠ {monitor} isn't connected: what is sent here keeps playing, but nothing is \
                 shown until it is back or you choose another monitor"
            ),
            Some(STOP_RED),
        ),
        Some(DisplayState::OnMainWindowDisplay(_)) => (
            "⚠ NewQ's main window is on this monitor, so displays don't cover it".to_string(),
            Some(STOP_RED),
        ),
        _ => (
            "Not assigned to a monitor: shown in the main window only".to_string(),
            None,
        ),
    }
}

/// The show's displays: each is assigned by hand to a monitor, and stays on
/// it whatever is plugged in or out. Cues are sent to them.
fn displays_panel(
    ui: &mut Ui,
    show: &mut Show,
    engine: &mut Engine,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = ui.menu_button("+ Add", |ui| {
                let r = ui.button("Display");
                note_page_add(ui, "Displays ▸ + Add ▸ Display", &r);
                if r.clicked() {
                    actions.push(Action::AddDisplay);
                    ui.close();
                }
                let r = ui.button("Blended projectors").on_hover_text(
                    "Two projectors that overlap and share one wide picture, with the \
                     overlap faded so it doesn't show",
                );
                note_page_add(ui, "Displays ▸ + Add ▸ Blended projectors", &r);
                if r.clicked() {
                    actions.push(Action::AddBlendedPair);
                    ui.close();
                }
                let r = ui.button("Canvas").on_hover_text(CANVAS_WORDS);
                note_page_add(ui, "Displays ▸ + Add ▸ Canvas", &r);
                if r.clicked() {
                    actions.push(Action::AddCanvas);
                    ui.close();
                }
            });
            note_page_add(ui, "Displays ▸ + Add", &r.response);
        });
    });
    ui.label(
        RichText::new(
            "Assign each display to a monitor. It stays on that monitor: if it is unplugged, \
             nothing moves to another one.",
        )
        .weak()
        .small(),
    );
    let n_displays = show.outputs.iter().filter(|o| !o.is_sub_display()).count();
    // For the "Shows" choice: the displays that can be taken a part of (not
    // sub displays, and not ones that show part of another), the ones that
    // are, and how big each picture is.
    let sources: Vec<(OutputId, String)> = show
        .outputs
        .iter()
        .filter(|o| !o.is_sub_display() && show.part_of(o.id).is_none())
        .filter(|o| show.mapped_projector(o.id).is_none())
        .map(|o| (o.id, display_label(show, o.id)))
        .collect();
    let stage_roles: HashMap<OutputId, StageRole> = show
        .outputs
        .iter()
        .filter_map(|o| Some((o.id, StageRole::of(show, o.id)?)))
        .collect();
    let screens: Vec<(crate::stage3d::SurfaceId, String)> = show
        .stage3d
        .surfaces
        .iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();
    let screen_choices: HashSet<OutputId> = stage_edit::feed_choices(show)
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    let shared: HashSet<OutputId> = show
        .outputs
        .iter()
        .filter(|o| show.is_shared(o.id))
        .map(|o| o.id)
        .collect();
    let picture_sizes: HashMap<OutputId, (u32, u32)> = show
        .outputs
        .iter()
        .map(|o| (o.id, o.picture.unwrap_or((1920, 1080))))
        .collect();
    let subs: Vec<(OutputId, String)> = show
        .outputs
        .iter()
        .filter_map(|o| Some((o.within?, o.name.clone())))
        .collect();
    let audio_names: Vec<(AudioOutputId, String)> = show
        .audio_outputs
        .iter()
        .map(|o| (o.id, o.name.clone()))
        .collect();
    let stage = stage_edit::StageItems::of(show);
    for (di, d) in show
        .outputs
        .iter_mut()
        .filter(|o| !o.is_sub_display())
        .enumerate()
    {
        let state = st.display_states.get(&d.id).copied();
        let role = stage_roles.get(&d.id);
        let on_a_screen = matches!(role, Some(StageRole::Canvas(_) | StageRole::AlsoOnStage(_)));
        let framed = egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}", di + 1)).strong().size(18.0));
                ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(140.0));
                if let Some(tag) = role.and_then(StageRole::tag) {
                    let r = ui.label(RichText::new(tag).strong().color(CANVAS_TAG));
                    stage_edit::note(ui, &format!("Displays ▸ {} ▸ {tag}", d.name), &r);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if n_displays > 1
                        && ui
                            .small_button("🗑")
                            .on_hover_text("Remove display")
                            .clicked()
                    {
                        actions.push(Action::RemoveOutput(d.id));
                    }
                });
            });
            let elsewhere = d.computer.filter(|c| *c != st.net.me.id);
            let shown = match (&d.monitor, state, elsewhere) {
                (None, _, _) => no_monitor_words(on_a_screen).to_string(),
                (Some(r), _, Some(c)) => format!("{}: {}", st.net.name_of(c), r.name),
                (
                    Some(_),
                    Some(DisplayState::Connected(i) | DisplayState::OnMainWindowDisplay(i)),
                    None,
                ) => monitor_label(st, i),
                (Some(r), _, None) => format!("{} (not connected)", r.name),
            };
            // The primary of a show network offers the other computers'
            // monitors too, under the names of their computers.
            let others = if st.net.is_primary() {
                st.net.computers()
            } else {
                Vec::new()
            };
            let menu = egui::ComboBox::from_id_salt(("display_monitor", d.id.0))
                .width(ui.available_width() - 8.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(d.monitor.is_none(), no_monitor_words(on_a_screen))
                        .clicked()
                    {
                        d.monitor = None;
                        d.computer = None;
                        d.twins = 1;
                    }
                    if !others.is_empty() {
                        ui.label(RichText::new(format!("{} (this computer)", st.net.name)).weak().small());
                    }
                    for i in 0..st.monitors.len() {
                        let chosen = elsewhere.is_none()
                            && matches!(
                                state,
                                Some(DisplayState::Connected(c) | DisplayState::OnMainWindowDisplay(c))
                                    if c == i
                            );
                        if ui.selectable_label(chosen, monitor_label(st, i)).clicked() {
                            let keys = monitor_keys(&st.monitors);
                            d.monitor = Some(keys[i].reference(i));
                            d.computer = None;
                            d.twins = twins_of(&keys, i);
                        }
                    }
                    for p in &others {
                        let Some(s) = &p.status else { continue };
                        ui.separator();
                        ui.label(RichText::new(&p.name).weak().small());
                        if s.monitors.is_empty() {
                            ui.label(RichText::new("no monitors").weak().small());
                        }
                        let keys: Vec<MonitorKey> = s.monitors.iter().map(|m| m.key()).collect();
                        let found = (elsewhere == Some(p.id))
                            .then(|| display_state(d.monitor.as_ref(), d.twins, &keys, None));
                        for (i, m) in s.monitors.iter().enumerate() {
                            let chosen = matches!(
                                found,
                                Some(DisplayState::Connected(c) | DisplayState::OnMainWindowDisplay(c))
                                    if c == i
                            );
                            let label = format!(
                                "{}: {}: {} ({}×{})",
                                p.name,
                                i + 1,
                                m.identity,
                                m.size.0,
                                m.size.1
                            );
                            let r = ui.selectable_label(chosen, label);
                            #[cfg(test)]
                            ui.data_mut(|data| {
                                data.get_temp_mut_or_default::<Vec<(String, egui::Rect)>>(
                                    egui::Id::new("remote_monitors"),
                                )
                                .push((format!("{}:{i}", p.id), r.rect))
                            });
                            if r.clicked() {
                                d.monitor = Some(keys[i].reference(i));
                                d.computer = Some(p.id);
                                d.twins = twins_of(&keys, i);
                            }
                        }
                    }
                });
            #[cfg(test)]
            {
                let r = menu.response.rect;
                ui.data_mut(|data| {
                    data.get_temp_mut_or_default::<Vec<(u64, egui::Rect)>>(egui::Id::new(
                        "display_monitor_menus",
                    ))
                    .push((d.id.0, r))
                });
            }
            let _ = menu.response.on_hover_text(
                "The monitor this display is shown on. On the primary of a show network, the \
                 other computers' monitors are offered too.",
            );
            let (text, color) = display_status(d, st);
            let on: Vec<&str> = subs
                .iter()
                .filter(|(w, _)| *w == d.id)
                .map(|(_, n)| n.as_str())
                .collect();
            let text = if on.is_empty() {
                text
            } else {
                format!("{text} · sub displays: {}", on.join(", "))
            };
            let label = RichText::new(text).small();
            ui.label(match color {
                Some(c) => label.color(c),
                None => label.weak(),
            });
            stage_role_lines(ui, d, role, &screens, &screen_choices, actions);
            if matches!(role, Some(StageRole::Canvas(_))) {
                canvas_layout::rows(ui, d, &show.stage3d.viewpoints);
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut d.enabled, "On");
                pattern_picker(
                    ui,
                    ("display_pattern", d.id.0),
                    &mut d.test_pattern,
                    &mut d.pattern,
                    &mut d.pattern_number,
                );
            });
            let state_size = match state {
                Some(DisplayState::Connected(i) | DisplayState::OnMainWindowDisplay(i)) => {
                    st.monitors.get(i).map(|m| m.size)
                }
                _ => None,
            };
            if let Some(StageRole::Mapped { projector, name, .. }) = role {
                // Mapped: the 3D stage decides what it shows and where.
                mapped_shows_row(ui, d, *projector, name, actions);
                if let Some(p) = show
                    .stage3d
                    .projectors
                    .iter_mut()
                    .find(|p| p.id == *projector)
                {
                    fine_tune_editor(ui, d.id, &d.name, &mut p.fine, st, actions);
                }
            } else {
                shared_picture_editor(
                    ui,
                    d,
                    &sources,
                    &stage,
                    shared.contains(&d.id),
                    // A canvas, or one made to be (no monitor, a picture of its own).
                    matches!(role, Some(StageRole::Canvas(_)))
                        || (d.monitor.is_none() && d.picture.is_some()),
                    &picture_sizes,
                    actions,
                );
                if !d.is_sub_display() {
                    mpcdi_ui::editor(ui, d, st, actions);
                    if d.mpcdi.as_ref().is_some_and(|m| m.in_use()) {
                        ui.label(RichText::new(mpcdi_ui::SET_ASIDE).weak().small());
                    }
                }
                corner_pin_editor(ui, d, st, actions);
            }
            edge_blend_editor(ui, d, state_size.unwrap_or((1920, 1080)));
            if !d.is_sub_display() {
                precision_row(ui, d);
                range_row(ui, d, st.output_hdr.get(&d.id).copied());
            }
            stream_editor(ui, d, engine, st, &audio_names, actions);
        });
        // One just added (at the bottom), or asked for from another page, is
        // brought into sight, its top at the top of the page. It is asked for
        // until its top is in sight: a pass that egui throws away (a page
        // just opened has one) takes the scroll with it.
        if st.reveal_display.get() == Some(d.id) {
            if ui.clip_rect().contains(framed.response.rect.left_top()) {
                st.reveal_display.set(None);
            } else {
                framed.response.scroll_to_me(Some(Align::Min));
            }
        }
        #[cfg(test)]
        ui.data_mut(|m| {
            m.get_temp_mut_or_default::<Vec<(u64, egui::Rect)>>(egui::Id::new("display_frames"))
                .push((d.id.0, framed.response.rect))
        });
    }
    align_ui::section(ui, actions);
}

/// The words of a display's *Shows* row.
pub(crate) const SHOWS_ROW: &str = "Shows";

/// What *+ Add ▸ Canvas* makes, in words.
pub(crate) const CANVAS_WORDS: &str = "A display with no monitor, for a screen of the 3D stage to \
     show: send cues to it, and the projectors that light the screen show them where they land";

/// The colour of the *Canvas* tag beside a display's name.
const CANVAS_TAG: Color32 = Color32::from_rgb(110, 190, 240);

/// The words of a display's monitor menu for no monitor: a canvas's
/// (`on_a_screen`) or one shown only in the previews.
pub(crate) fn no_monitor_words(on_a_screen: bool) -> &'static str {
    if on_a_screen {
        "No monitor (a canvas for the stage's screens)"
    } else {
        "No monitor (previews only)"
    }
}

/// What a display is to the 3D stage (mapping plan 4.3), for its row on the
/// Displays page. Worked out each frame, never stored.
enum StageRole {
    /// A canvas: no monitor, and these screens show it.
    Canvas(Vec<(crate::stage3d::SurfaceId, String)>),
    /// It has a monitor and these screens show it too (an LED wall).
    AlsoOnStage(Vec<(crate::stage3d::SurfaceId, String)>),
    /// A mapped projector's: it shows the stage's screens through it; `cues`
    /// are sent to it all the same (and not seen).
    Mapped {
        projector: crate::stage3d::ProjectorId,
        name: String,
        cues: usize,
    },
}

impl StageRole {
    fn of(show: &Show, id: OutputId) -> Option<StageRole> {
        if let Some(p) = show.mapped_projector(id) {
            let cues = show
                .cues
                .iter()
                .filter(|c| c.kind.media().is_some_and(|m| m.output == Some(id)))
                .count();
            return Some(StageRole::Mapped {
                projector: p.id,
                name: p.name.clone(),
                cues,
            });
        }
        let screens: Vec<_> = show
            .screens_showing(id)
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect();
        if show.is_canvas(id) {
            Some(StageRole::Canvas(screens))
        } else if !screens.is_empty() && show.output(id).is_some_and(|o| o.monitor.is_some()) {
            Some(StageRole::AlsoOnStage(screens))
        } else {
            None
        }
    }

    /// The tag beside the display's name.
    fn tag(&self) -> Option<&'static str> {
        match self {
            StageRole::Canvas(_) => Some("Canvas"),
            StageRole::Mapped { .. } => Some("Mapped"),
            StageRole::AlsoOnStage(_) => None,
        }
    }
}

/// The lines under a display's monitor that say what it is to the 3D stage:
/// the screens a canvas is shown on (each a way to it), the screens an LED
/// wall's display is also on, the cues a mapped projector's display won't
/// show, or, for a display with no monitor on no screen, a menu to put it on
/// one.
fn stage_role_lines(
    ui: &mut Ui,
    d: &OutputConfig,
    role: Option<&StageRole>,
    screens: &[(crate::stage3d::SurfaceId, String)],
    choices: &HashSet<OutputId>,
    actions: &mut Vec<Action>,
) {
    let to_screens = |ui: &mut Ui,
                      words: &str,
                      on: &[(crate::stage3d::SurfaceId, String)],
                      actions: &mut Vec<Action>| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(words).small());
            for (s, name) in on {
                let r = ui
                    .small_button(name)
                    .on_hover_text(format!("{}: {name}", settings::STAGE_SCREENS.path()));
                stage_edit::note(ui, &format!("Displays ▸ {} ▸ {words} {name}", d.name), &r);
                if r.clicked() {
                    actions.push(Action::OpenScreen(*s));
                }
            }
        });
    };
    match role {
        Some(StageRole::Canvas(on)) => to_screens(ui, "Shown on:", on, actions),
        Some(StageRole::AlsoOnStage(on)) => to_screens(ui, "Also on the stage:", on, actions),
        Some(StageRole::Mapped { cues, .. }) if *cues > 0 => {
            let words = match cues {
                1 => "1 cue is sent to this display. It isn't seen while the display is \
                      mapped: send it to a canvas."
                    .to_string(),
                n => format!(
                    "{n} cues are sent to this display. They aren't seen while it is mapped: \
                     send them to a canvas."
                ),
            };
            settings::warning(ui, &words);
        }
        Some(StageRole::Mapped { .. }) => {}
        None => {
            let alone = d.monitor.is_none()
                && d.part_of.is_none()
                && d.source.is_none()
                && choices.contains(&d.id);
            if !alone {
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("On no screen of the 3D stage.")
                        .weak()
                        .small(),
                );
                if screens.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Add a screen on {} to make it a canvas.",
                            settings::STAGE_SCREENS.path()
                        ))
                        .weak()
                        .small(),
                    );
                    return;
                }
                let menu = format!("Displays ▸ {} ▸ Put it on a screen", d.name);
                let r = ui.menu_button("Put it on a screen ⏷", |ui| {
                    for (s, name) in screens {
                        let r = ui.button(name);
                        stage_edit::note(ui, &format!("{menu} ▸ {name}"), &r);
                        if r.clicked() {
                            actions.push(Action::PutOnScreen(d.id, *s));
                            ui.close();
                        }
                    }
                });
                stage_edit::note(ui, &menu, &r.response);
                r.response.on_hover_text(
                    "Make it a canvas: the screen shows its picture, and the projectors that \
                     light the screen show it where it lands",
                );
            });
        }
    }
}

/// A mapped projector's display's *Shows* row: the stage's screens through
/// its projector, greyed, with the way to the projector.
fn mapped_shows_row(
    ui: &mut Ui,
    d: &OutputConfig,
    projector: crate::stage3d::ProjectorId,
    name: &str,
    actions: &mut Vec<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(SHOWS_ROW);
        ui.label(RichText::new(format!("The stage's screens, through {name}")).weak());
        let r = ui
            .small_button(format!("Open {name}"))
            .on_hover_text(format!("{}: {name}", settings::STAGE_PROJECTORS.path()));
        stage_edit::note(ui, &format!("Displays ▸ {} ▸ Open {name}", d.name), &r);
        if r.clicked() {
            actions.push(Action::OpenProjector(projector));
        }
    });
    ui.label(
        RichText::new(
            "Mapped: the 3D stage decides this. Fine-tune it on the projector. Its corners, \
             warp and part of a picture are kept for when Mapped is switched off.",
        )
        .weak()
        .small(),
    );
}

/// What a display shows: its own cues, a part of another display's picture
/// (which several projectors can share between them), or the 3D stage. Also,
/// for a picture that is shared, how big it is.
#[allow(clippy::too_many_arguments)]
fn shared_picture_editor(
    ui: &mut Ui,
    d: &mut OutputConfig,
    sources: &[(OutputId, String)],
    stage: &stage_edit::StageItems,
    is_shared: bool,
    is_canvas: bool,
    picture_sizes: &HashMap<OutputId, (u32, u32)>,
    actions: &mut Vec<Action>,
) {
    let current = d.part_of.map(|p| p.display);
    let menu = format!("Displays ▸ {} ▸ {SHOWS_ROW}", d.name);
    ui.horizontal(|ui| {
        ui.label(SHOWS_ROW);
        // A part of another's picture comes first: such a display shows
        // that one's, the stage too, whatever a hand-written file says.
        let shown = match (&d.source, current) {
            (_, Some(id)) => sources
                .iter()
                .find(|(s, _)| *s == id)
                .map_or("Its own cues".to_string(), |(_, n)| format!("Part of {n}")),
            (Some(s), None) => stage_edit::stage_source_words(s),
            (None, None) => "Its own cues".to_string(),
        };
        let r = egui::ComboBox::from_id_salt(("display_part", d.id.0))
            .selected_text(shown)
            .height(480.0)
            .show_ui(ui, |ui| {
                let own = current.is_none() && d.source.is_none();
                let r = ui.selectable_label(own, "Its own cues");
                stage_edit::note(ui, &format!("{menu} ▸ Its own cues"), &r);
                if r.clicked() && !own {
                    d.source = None;
                    if current.is_some() {
                        actions.push(Action::ShowPartOf(d.id, None));
                    }
                }
                // A display that others show part of can't itself show part
                // of another.
                if !is_shared {
                    for (id, name) in sources.iter().filter(|(id, _)| *id != d.id) {
                        let r =
                            ui.selectable_label(current == Some(*id), format!("Part of {name}"));
                        stage_edit::note(ui, &format!("{menu} ▸ Part of {name}"), &r);
                        if r.clicked() && current != Some(*id) {
                            actions.push(Action::ShowPartOf(d.id, Some(*id)));
                        }
                    }
                }
                ui.separator();
                stage.items(ui, &menu, d.id, &mut d.source);
            })
            .response
            .on_hover_text(
                "What this display shows. Several projectors can show one wide picture \
                 between them: make one display the whole picture and the others parts of \
                 it, and send cues to the whole picture. A display can show the 3D stage \
                 instead of its cues.",
            );
        stage_edit::note(ui, &menu, &r);
    });
    if d.source.is_some() && current.is_none() && stage.on_a_screen(d.id) {
        settings::warning(
            ui,
            "This display is on a screen of the 3D stage: that screen is left blank (it \
             can't show itself).",
        );
    }
    if let Some(p) = &mut d.part_of {
        let (pw, ph) = picture_sizes
            .get(&p.display)
            .copied()
            .unwrap_or((1920, 1080));
        let (pw, ph) = (pw as f32, ph as f32);
        egui::Grid::new(("part_of", d.id.0))
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for (row, label) in [(0, "Position"), (2, "Size")] {
                    ui.label(label);
                    ui.horizontal(|ui| {
                        for axis in 0..2 {
                            let i = row + axis;
                            let full = if axis == 0 { pw } else { ph };
                            let mut px = (p.area[i] * full).round();
                            if ui
                                .add(
                                    egui::DragValue::new(&mut px)
                                        .speed(1.0)
                                        .range(if row == 0 { 0.0 } else { 1.0 }..=full)
                                        .fixed_decimals(0)
                                        .prefix(["X ", "Y ", "W ", "H "][i])
                                        .suffix(" px"),
                                )
                                .changed()
                            {
                                p.area[i] = px / full;
                            }
                        }
                    });
                    ui.end_row();
                }
            });
        ui.label(
            RichText::new(format!(
                "of a {}×{} picture. Turn on the whole picture's test pattern to line the \
                 projectors up.",
                pw as u32, ph as u32
            ))
            .weak()
            .small(),
        );
    }
    if is_shared || is_canvas {
        let mut size = d.picture.unwrap_or((1920, 1080));
        ui.horizontal(|ui| {
            ui.label("Picture size");
            let w = ui.add(
                egui::DragValue::new(&mut size.0)
                    .range(1..=16_384)
                    .speed(4.0)
                    .suffix(" px"),
            );
            ui.label("×");
            let h = ui.add(
                egui::DragValue::new(&mut size.1)
                    .range(1..=16_384)
                    .speed(4.0)
                    .suffix(" px"),
            );
            if w.changed() || h.changed() {
                d.picture = Some(size);
            }
        })
        .response
        .on_hover_text(if is_shared {
            "How big the shared picture is: the projectors show parts of it"
        } else {
            "How big the canvas's picture is: what is laid out on it, before the screens \
             and the projectors that show them"
        });
    }
}

/// Sending a display's picture out as video: to a virtual camera (Linux), to
/// OBS over the network, or anywhere FFmpeg can send it.
fn stream_editor(
    ui: &mut Ui,
    d: &mut OutputConfig,
    engine: &mut Engine,
    st: &UiState,
    audio_names: &[(AudioOutputId, String)],
    actions: &mut Vec<Action>,
) {
    use crate::show::{ServerProtocol, StreamKind, StreamOut};
    let on = d.stream.as_ref().is_some_and(|s| s.enabled);
    egui::CollapsingHeader::new(if on { "Send out ●" } else { "Send out" })
        .id_salt(("stream", d.id.0))
        .default_open(on)
        .show(ui, |ui| {
            let s = d.stream.get_or_insert_with(StreamOut::default);
            ui.checkbox(&mut s.enabled, "Send this display's picture out as video");
            let label = |k: &StreamKind| match k {
                StreamKind::VirtualCamera { .. } => "Virtual camera",
                StreamKind::Udp { .. } => "Network stream (for OBS)",
                StreamKind::Custom { .. } => "Custom FFmpeg output",
                StreamKind::Ndi { .. } => "NDI source",
                StreamKind::DeckLink { .. } => "Blackmagic output (UltraStudio, DeckLink)",
                StreamKind::Record { .. } => "Record to a file",
                StreamKind::Server { .. } => "Streaming server (MediaMTX)",
            };
            egui::Grid::new(("stream_grid", d.id.0))
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    ui.label("To");
                    egui::ComboBox::from_id_salt(("stream_kind", d.id.0))
                        .selected_text(label(&s.kind))
                        .show_ui(ui, |ui| {
                            let options = [
                                StreamKind::VirtualCamera {
                                    device: String::new(),
                                },
                                StreamKind::Udp {
                                    host: "127.0.0.1".into(),
                                    port: 5000,
                                },
                                StreamKind::Ndi {
                                    name: "NewQ".into(),
                                },
                                StreamKind::server(ServerProtocol::Rtsp),
                                StreamKind::DeckLink {
                                    device: String::new(),
                                    size: String::new(),
                                    ntsc: false,
                                },
                                StreamKind::Record {
                                    folder: String::new(),
                                    codec: Default::default(),
                                    container: Default::default(),
                                    kbps: 16_000,
                                    area: None,
                                    audio: None,
                                },
                                StreamKind::Custom {
                                    args: String::new(),
                                },
                            ];
                            for o in options {
                                let same =
                                    std::mem::discriminant(&s.kind) == std::mem::discriminant(&o);
                                // A camera can only be made on Linux.
                                if matches!(o, StreamKind::VirtualCamera { .. })
                                    && !cfg!(target_os = "linux")
                                {
                                    continue;
                                }
                                if ui.selectable_label(same, label(&o)).clicked() && !same {
                                    s.kind = o;
                                }
                            }
                        });
                    ui.end_row();
                    match &mut s.kind {
                        StreamKind::VirtualCamera { device } => {
                            // (The list is looked for when it is first wanted.)
                            let cameras: Vec<String> = engine.cameras().to_vec();
                            ui.label("Camera");
                            egui::ComboBox::from_id_salt(("stream_device", d.id.0))
                                .selected_text(if device.is_empty() {
                                    "(choose a loopback device)".to_string()
                                } else {
                                    device_label(device)
                                })
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    for c in &cameras {
                                        ui.selectable_value(device, c.clone(), device_label(c));
                                    }
                                });
                            ui.end_row();
                        }
                        StreamKind::Udp { host, port } => {
                            ui.label("Address");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(host).desired_width(120.0));
                                ui.label(":");
                                ui.add(egui::DragValue::new(port).range(1..=65535).speed(1.0));
                            });
                            ui.end_row();
                        }
                        StreamKind::Ndi { name } => {
                            ui.label("Name");
                            ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                            ui.end_row();
                        }
                        StreamKind::Record {
                            folder,
                            codec,
                            container,
                            kbps,
                            area,
                            audio,
                        } => {
                            ui.label("Folder");
                            ui.horizontal(|ui| {
                                // A copy is edited and taken when the box is left, so a folder
                                // typed letter by letter is not a recording started in each.
                                let typed_id = egui::Id::new(("record_folder", d.id.0));
                                let mut typed = ui
                                    .data(|m| m.get_temp::<String>(typed_id))
                                    .unwrap_or_else(|| folder.clone());
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut typed)
                                        .hint_text(
                                            crate::stream::default_record_folder()
                                                .to_string_lossy()
                                                .into_owned(),
                                        )
                                        .desired_width(200.0),
                                );
                                if r.lost_focus() {
                                    *folder = typed.clone();
                                }
                                if r.has_focus() {
                                    ui.data_mut(|m| m.insert_temp(typed_id, typed));
                                } else {
                                    ui.data_mut(|m| m.remove_temp::<String>(typed_id));
                                }
                                // On a thread of its own (`start_dialog`): the show
                                // goes on while the folder is chosen.
                                if ui.button("Browse…").clicked() {
                                    actions.push(Action::AskFile(DialogFor::RecordFolder(d.id)));
                                }
                            });
                            ui.end_row();
                            ui.label("Codec");
                            ui.horizontal(|ui| {
                                for c in crate::show::RecordCodec::ALL {
                                    ui.selectable_value(codec, c, c.label());
                                }
                            });
                            ui.end_row();
                            ui.label("Container");
                            ui.horizontal(|ui| {
                                for c in crate::show::RecordContainer::ALL {
                                    ui.selectable_value(container, c, c.label());
                                }
                            });
                            ui.end_row();
                            if *container != crate::show::RecordContainer::Mkv {
                                ui.label("");
                                ui.label(
                                    RichText::new(
                                        "⚠ If NewQ or the computer stops suddenly, a recording \
                                         that isn't MKV can be left corrupted and unplayable. \
                                         MKV survives that.",
                                    )
                                    .color(egui::Color32::from_rgb(230, 160, 40))
                                    .small(),
                                );
                                ui.end_row();
                            }
                            ui.label("Bitrate");
                            ui.add(
                                egui::DragValue::new(kbps)
                                    .range(200..=100_000)
                                    .speed(100.0)
                                    .suffix(" kbps"),
                            );
                            ui.end_row();
                            ui.label("Sound");
                            ui.vertical(|ui| {
                                let mut on = audio.is_some();
                                if ui
                                    .checkbox(&mut on, "Record sound")
                                    .on_hover_text(
                                        "A copy of what one of the show's audio outputs plays, \
                                         recorded as AAC with the picture",
                                    )
                                    .changed()
                                {
                                    *audio = on.then(crate::show::RecordAudio::default);
                                }
                                if let Some(a) = audio {
                                    let name = match a.output {
                                        Some(id) => audio_names
                                            .iter()
                                            .find(|(i, _)| *i == id)
                                            .map_or("(removed audio output)".to_string(), |(_, n)| n.clone()),
                                        None => "Default audio output".to_string(),
                                    };
                                    ui.horizontal(|ui| {
                                        egui::ComboBox::from_id_salt(("record_audio", d.id.0))
                                            .selected_text(name)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut a.output,
                                                    None,
                                                    "Default audio output",
                                                );
                                                for (id, n) in audio_names {
                                                    ui.selectable_value(&mut a.output, Some(*id), n);
                                                }
                                            });
                                        ui.label("Channels");
                                        let mut first = a.channel + 1;
                                        if ui
                                            .add(egui::DragValue::new(&mut first).range(1..=64))
                                            .changed()
                                        {
                                            a.channel = first - 1;
                                        }
                                        ui.label(format!("and {}", first + 1));
                                    });
                                }
                            });
                            ui.end_row();
                            ui.label("Area");
                            ui.vertical(|ui| {
                                let mut part = area.is_some();
                                if ui.checkbox(&mut part, "Record only part of the picture").changed() {
                                    *area = part.then(crate::show::RecordArea::default);
                                }
                                if let Some(a) = area {
                                    ui.horizontal(|ui| {
                                        let pct = |ui: &mut Ui, label: &str, v: &mut f32| {
                                            ui.label(label);
                                            let mut p = *v * 100.0;
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut p)
                                                        .range(0.0..=100.0)
                                                        .speed(0.5)
                                                        .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                *v = p / 100.0;
                                            }
                                        };
                                        pct(ui, "Left", &mut a.x);
                                        pct(ui, "Top", &mut a.y);
                                        pct(ui, "Width", &mut a.w);
                                        pct(ui, "Height", &mut a.h);
                                    });
                                    *a = a.clamped();
                                }
                            });
                            ui.end_row();
                        }
                        StreamKind::DeckLink { device, size, ntsc } => {
                            // The devices are looked for when asked (it runs FFmpeg).
                            let found_id = egui::Id::new(("decklink_outputs", d.id.0));
                            let wait_id = egui::Id::new(("decklink_waiting", d.id.0));
                            if let Some(rx) = ui.data(|m| m.get_temp::<Option<crossbeam_channel::Receiver<Vec<String>>>>(wait_id)).flatten() {
                                if let Ok(list) = rx.try_recv() {
                                    ui.data_mut(|m| {
                                        m.insert_temp(found_id, list);
                                        m.insert_temp(wait_id, None::<crossbeam_channel::Receiver<Vec<String>>>);
                                    });
                                } else {
                                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                                }
                            }
                            ui.label("Device");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(device)
                                        .hint_text("e.g. UltraStudio Express Monitor")
                                        .desired_width(200.0),
                                );
                                if ui
                                    .button("Find")
                                    .on_hover_text("Look for Blackmagic devices that can be sent to")
                                    .clicked()
                                {
                                    // Asked on a thread: it runs FFmpeg, which can take a while.
                                    let rx = engine.decklink_outputs_later();
                                    ui.data_mut(|m| m.insert_temp(wait_id, Some(rx)));
                                }
                            });
                            ui.end_row();
                            if let Some(list) = ui.data(|m| m.get_temp::<Vec<String>>(found_id)) {
                                ui.label("");
                                if list.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "None found: this FFmpeg needs DeckLink support and \
                                             Blackmagic's Desktop Video installed.",
                                        )
                                        .weak()
                                        .small(),
                                    );
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        for n in &list {
                                            if ui.small_button(n).clicked() {
                                                *device = n.clone();
                                            }
                                        }
                                    });
                                }
                                ui.end_row();
                            }
                            ui.label("Size");
                            ui.add(
                                egui::TextEdit::singleline(size)
                                    .hint_text("display's own size, or e.g. 1920x1080")
                                    .desired_width(200.0),
                            );
                            ui.end_row();
                            ui.label("Rate");
                            ui.checkbox(ntsc, "29.97 / 59.94 style (the frame rate divided by 1.001)")
                                .on_hover_text("For a mode such as 1080p59.94 rather than 1080p60");
                            ui.end_row();
                        }
                        StreamKind::Server {
                            protocol,
                            host,
                            port,
                            path,
                            kbps,
                            adapter,
                            player_port,
                            host_here,
                            encoder,
                        } => {
                            ui.label("Protocol");
                            ui.horizontal(|ui| {
                                for p in ServerProtocol::ALL {
                                    if ui.selectable_label(*protocol == p, p.label()).clicked()
                                        && *protocol != p
                                    {
                                        // Keep a port the user typed; swap a default one.
                                        if *port == protocol.default_port() {
                                            *port = p.default_port();
                                        }
                                        *protocol = p;
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Server");
                            ui.vertical(|ui| {
                                if ui
                                    .checkbox(host_here, "Run the server in NewQ")
                                    .on_hover_text(
                                        "NewQ starts the MediaMTX that comes with it and stops \
                                         it with the stream: nothing else to install or run",
                                    )
                                    .changed()
                                    && *host_here
                                {
                                    // Ticking it here is allowing it on this computer.
                                    st.hosting_allow_request.set(true);
                                }
                                if !*host_here {
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(host).desired_width(120.0),
                                        );
                                        ui.label(":");
                                        ui.add(
                                            egui::DragValue::new(port).range(1..=65535).speed(1.0),
                                        );
                                    });
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label("Port");
                                        ui.add(
                                            egui::DragValue::new(port).range(1..=65535).speed(1.0),
                                        );
                                    });
                                }
                            });
                            ui.end_row();
                            ui.label("Network adapter");
                            let list = cached_adapters(ui).1;
                            let shown = match crate::streamlink::adapter_ip(adapter, &list) {
                                _ if adapter.trim().is_empty() => "Automatic (all)".to_string(),
                                Some(ip) => format!("{adapter} ({ip})"),
                                None => format!("{adapter} (not connected)"),
                            };
                            egui::ComboBox::from_id_salt(("stream_adapter", d.id.0))
                                .selected_text(shown)
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(adapter, String::new(), "Automatic (all)");
                                    for a in &list {
                                        ui.selectable_value(adapter, a.name.clone(), a.label());
                                    }
                                })
                                .response
                                .on_hover_text(
                                    "The network connection viewers reach the stream by. With the \
                                     server in NewQ it only listens there; the player link and QR \
                                     code carry this adapter's address",
                                );
                            ui.end_row();
                            ui.label("Stream name");
                            ui.add(egui::TextEdit::singleline(path).desired_width(120.0));
                            ui.end_row();
                            ui.label("Web player port");
                            ui.add(
                                egui::DragValue::new(player_port)
                                    .range(1..=65535)
                                    .speed(1.0),
                            )
                            .on_hover_text(
                                "Where MediaMTX serves its web player (8889 by default): \
                                     the page the QR code opens",
                            );
                            ui.end_row();
                            ui.label("Bitrate");
                            ui.add(
                                egui::DragValue::new(kbps)
                                    .range(200..=100_000)
                                    .speed(50.0)
                                    .suffix(" kbps"),
                            );
                            ui.end_row();
                            ui.label("Encoder");
                            let shown = if encoder.is_empty() {
                                "Automatic".to_string()
                            } else {
                                format!("{} ({encoder})", crate::stream::encoder_label(encoder))
                            };
                            egui::ComboBox::from_id_salt(("stream_encoder", d.id.0))
                                .selected_text(shown)
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(encoder, String::new(), "Automatic");
                                    for name in crate::stream::encoder_names() {
                                        ui.selectable_value(
                                            encoder,
                                            name.to_string(),
                                            format!(
                                                "{} ({name})",
                                                crate::stream::encoder_label(name)
                                            ),
                                        );
                                    }
                                })
                                .response
                                .on_hover_text(
                                    "Automatic uses the first encoder that works on this \
                                     computer. If viewers see no picture, try OpenH264 \
                                     (software): it works everywhere, with more load on the \
                                     processor. The log says which one was used.",
                                );
                            ui.end_row();
                        }
                        StreamKind::Custom { args } => {
                            ui.label("FFmpeg output");
                            ui.add(
                                egui::TextEdit::singleline(args)
                                    .desired_width(240.0)
                                    .hint_text("-c:v libx264 -f flv rtmp://…"),
                            );
                            ui.end_row();
                        }
                    }
                    ui.label("Picture");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.height)
                                .range(16..=2160)
                                .speed(4.0)
                                .suffix(" px tall"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s.fps)
                                .range(1..=60)
                                .suffix(" fps"),
                        );
                    });
                    ui.end_row();
                });
            ui.label(
                RichText::new(match s.kind {
                    StreamKind::VirtualCamera { .. } => {
                        "Needs a v4l2loopback device, made with: sudo modprobe v4l2loopback \
                         video_nr=10 card_label=NewQ exclusive_caps=1. Zoom, Teams and OBS \
                         then list it as a camera. The sender must be on before the call starts."
                    }
                    StreamKind::Udp { .. } => {
                        "In OBS add a Media Source, untick Local File and give it \
                         udp://127.0.0.1:5000 (the same address and port). OBS's Virtual Camera \
                         then shows it in Zoom and Teams. About half a second behind."
                    }
                    StreamKind::Ndi { .. } => {
                        if crate::ndi::runtime_installed() {
                            "Other computers on the network list it as an NDI source with this \
                             name. Picture only, no sound."
                        } else {
                            "⚠ The NDI runtime isn't installed on this computer: get the NDI \
                             Runtime or NDI Tools from ndi.video, then restart NewQ."
                        }
                    }
                    StreamKind::Record { .. } => {
                        "Records the picture (and, if ticked, the sound) to a new file each time it \
                         starts, named by the day and time; changing a setting while it records \
                         starts a new file. The size is the height below; an area keeps only \
                         part of the picture. Stopping closes the file, which can take a few \
                         seconds."
                    }
                    StreamKind::DeckLink { .. } => {
                        "Sends the picture (no sound) to a Blackmagic UltraStudio or DeckLink \
                         output, such as an Express Monitor or Mini Monitor: SDI or HDMI, not a \
                         display. Needs an FFmpeg built with DeckLink (NewQ's own can't) and \
                         Blackmagic's Desktop Video. Its size and the frame rate must be one of \
                         the device's modes, e.g. 1920x1080 at 30 or 60."
                    }
                    StreamKind::Server { .. } => {
                        "Publishes H.264 (picture only) to a streaming server such as MediaMTX, \
                         which hands it to any number of viewers. The server must be running: \
                         viewers open, for RTSP, rtsp://server:8554/name. Uses libx264 if this \
                         FFmpeg has it, else the computer's hardware encoder. SRT needs an \
                         FFmpeg with libsrt (not NewQ's Mac one)."
                    }
                    StreamKind::Custom { .. } => {
                        "The arguments that follow the input: the picture arrives as raw RGBA, \
                         so give a codec and format. A problem is shown in the status bar."
                    }
                })
                .weak()
                .small(),
            );
            if let StreamKind::Server {
                protocol,
                host,
                port,
                path,
                adapter,
                player_port,
                host_here,
                ..
            } = &s.kind
            {
                server_share_panel(
                    ui,
                    d.id.0,
                    st,
                    ServerShare {
                        protocol: *protocol,
                        host,
                        port: *port,
                        path,
                        adapter,
                        player_port: *player_port,
                        host_here: *host_here,
                        on: s.enabled,
                    },
                );
            }
        });
    // A section that was opened and left alone isn't saved.
    if d.stream.as_ref() == Some(&StreamOut::default()) {
        d.stream = None;
    }
}

/// This computer's network adapters and its address on the local network,
/// looked up at most every few seconds (the lookup is a system call).
fn cached_adapters(ui: &Ui) -> (Option<std::net::IpAddr>, Vec<crate::streamlink::Adapter>) {
    type Cache = (
        f64,
        Option<std::net::IpAddr>,
        Vec<crate::streamlink::Adapter>,
    );
    let id = egui::Id::new("newq_adapters");
    let now = ui.input(|i| i.time);
    if let Some((at, lan, list)) = ui.data(|d| d.get_temp::<Cache>(id))
        && now - at < 4.0
    {
        return (lan, list);
    }
    let list = crate::streamlink::adapters();
    let lan = crate::web::lan_address();
    ui.data_mut(|d| d.insert_temp::<Cache>(id, (now, lan, list.clone())));
    (lan, list)
}

/// What the share panel needs to know about a streaming-server stream.
struct ServerShare<'a> {
    protocol: crate::show::ServerProtocol,
    host: &'a str,
    port: u16,
    path: &'a str,
    adapter: &'a str,
    player_port: u16,
    host_here: bool,
    on: bool,
}

type ProbeCell = std::sync::Arc<parking_lot::Mutex<Option<Vec<crate::streamlink::Probe>>>>;

/// For a streaming-server stream: how the server NewQ runs is doing, the links
/// viewers use, a QR code for the web player (so a phone needs no typing), and
/// a check that the server answers.
fn server_share_panel(ui: &mut Ui, id: u64, st: &UiState, s: ServerShare) {
    use crate::streamlink as link;
    if s.host_here {
        let (text, bad) = match &st.hosting {
            HostingStatus::Off => ("Server: starts when the stream is on".to_string(), false),
            HostingStatus::Running(h) => (
                match h.listen {
                    Some(ip) => format!("Server running in NewQ, listening on {ip}"),
                    None => "Server running in NewQ, listening on every adapter".to_string(),
                },
                false,
            ),
            HostingStatus::Missing => (
                "⚠ MediaMTX isn't with this copy of NewQ. Put the mediamtx program next to \
                 NewQ (or in a mediamtx folder there, or set NEWQ_MEDIAMTX_DIR)."
                    .to_string(),
                true,
            ),
            HostingStatus::NotAllowed => (
                "⚠ This computer hasn't been allowed to run a streaming server for a show."
                    .to_string(),
                true,
            ),
            HostingStatus::Failed(why) => (format!("⚠ The server stopped: {why}"), true),
        };
        let text = RichText::new(text).small();
        ui.label(if bad {
            text.color(ui.visuals().warn_fg_color)
        } else {
            text.weak()
        });
        if st.hosting == HostingStatus::NotAllowed
            && ui.button("Allow this computer to run a server").clicked()
        {
            st.hosting_allow_request.set(true);
        }
    }
    let (lan, list) = cached_adapters(ui);
    // One server serves every display that runs its own: when it is running,
    // its address and ports are the ones to give out, whatever this display says.
    let running = match (&st.hosting, s.host_here) {
        (HostingStatus::Running(h), true) => Some(*h),
        _ => None,
    };
    let port = running.map_or(s.port, |h| h.port_of(s.protocol));
    let player_port = running.map_or(s.player_port, |h| h.player);
    if let Some(h) = running
        && (port != s.port
            || player_port != s.player_port
            || h.listen
                .is_some_and(|ip| link::adapter_ip(s.adapter, &list) != Some(ip)))
    {
        ui.label(
            RichText::new(
                "Another display runs the server: it is used as it is, with that display's \
                 adapter and ports.",
            )
            .weak()
            .small(),
        );
    }
    // Where a viewer's device finds the server, and where NewQ itself sends to.
    let host_for_viewers = if s.host_here { "127.0.0.1" } else { s.host };
    let viewer = match running {
        Some(h) => h
            .listen
            .map(|ip| ip.to_string())
            .or_else(|| lan.map(|ip| ip.to_string())),
        None => link::viewer_host(host_for_viewers, s.adapter, &list, lan),
    };
    let Some(vh) = viewer else {
        ui.label(
            RichText::new(
                "⚠ No network address a phone could reach: connect to a network, or choose a \
                 network adapter.",
            )
            .small()
            .color(ui.visuals().warn_fg_color),
        );
        return;
    };
    let viewer_port = if s.host_here || port != 0 { port } else { 0 };
    let player = link::player_url(&vh, player_port, s.path);
    let direct = link::stream_link(s.protocol, &vh, viewer_port, s.path);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Player link");
        ui.add(egui::Label::new(RichText::new(&player).monospace()).selectable(true));
        if ui.small_button("Copy").clicked() {
            ui.ctx().copy_text(player.clone());
        }
    });
    ui.horizontal(|ui| {
        ui.label(format!("{} link", s.protocol.label()));
        ui.add(egui::Label::new(RichText::new(&direct).monospace()).selectable(true));
        if ui.small_button("Copy").clicked() {
            ui.ctx().copy_text(direct.clone());
        }
    });
    let open_id = egui::Id::new(("stream_qr", id));
    let mut show_qr = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut show_qr, "Show QR code")
            .on_hover_text("A phone's camera opens the player link from it: no typing")
            .changed()
        {
            ui.data_mut(|d| d.insert_temp(open_id, show_qr));
        }
        let probe_id = egui::Id::new(("stream_probe", id));
        if ui
            .button("Test server")
            .on_hover_text("Checks that the server answers on its ports")
            .clicked()
        {
            let cell: ProbeCell = Default::default();
            ui.data_mut(|d| d.insert_temp(probe_id, cell.clone()));
            if s.host_here && !matches!(st.hosting, HostingStatus::Running(_)) {
                // Nothing to ask: the server NewQ runs starts with the stream.
                *cell.lock() = Some(vec![crate::streamlink::Probe {
                    what: "NewQ's server".into(),
                    result: Err(if s.on {
                        "isn't running yet: see the line above for why".into()
                    } else {
                        "starts when \"Send this display's picture out\" is ticked".into()
                    }),
                }]);
                return;
            }
            let protocol = s.protocol;
            let host = match running.and_then(|h| h.listen) {
                Some(ip) => ip.to_string(),
                None => link::publish_host(host_for_viewers, s.adapter, &list),
            };
            let ctx = ui.ctx().clone();
            std::thread::Builder::new()
                .name("stream-probe".into())
                .spawn(move || {
                    let r = link::probe_server(protocol, &host, port, player_port);
                    *cell.lock() = Some(r);
                    ctx.request_repaint();
                })
                .ok();
        }
    });
    if show_qr {
        draw_qr(ui, &player);
        ui.label(RichText::new(format!("Opens {player}")).weak().small());
    }
    if let Some(cell) = ui.data(|d| d.get_temp::<ProbeCell>(egui::Id::new(("stream_probe", id)))) {
        match &*cell.lock() {
            None => {
                ui.label(RichText::new("Checking…").weak().small());
            }
            Some(results) => {
                for p in results {
                    let (mark, text) = match &p.result {
                        Ok(t) => ("✔", format!("{}: answered in {} ms", p.what, t.as_millis())),
                        Err(e) => ("✖", format!("{}: {e}", p.what)),
                    };
                    let line = RichText::new(format!("{mark} {text}")).small();
                    ui.label(if p.result.is_err() {
                        line.color(ui.visuals().warn_fg_color)
                    } else {
                        line
                    });
                }
                if s.on && results.iter().any(|p| p.result.is_err()) && !s.host_here {
                    ui.label(
                        RichText::new("Is the server running? Tick \"Run the server in NewQ\" to have NewQ run it.")
                            .weak()
                            .small(),
                    );
                }
            }
        }
    }
}

/// Draw `text` as a QR code on a white square (a dark code on white is what
/// phones read, whatever the theme), with the quiet zone round it.
fn draw_qr(ui: &mut Ui, text: &str) {
    let Some((n, dark)) = crate::streamlink::qr_modules(text) else {
        ui.label(RichText::new("⚠ Too long for a QR code").small());
        return;
    };
    let quiet = 3usize;
    let total = (n + 2 * quiet) as f32;
    let cell = (200.0 / total).floor().max(2.0);
    let side = cell * total;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    for y in 0..n {
        for x in 0..n {
            if dark[y * n + x] {
                let min = rect.min + egui::vec2((x + quiet) as f32, (y + quiet) as f32) * cell;
                painter.rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(cell, cell)),
                    0.0,
                    Color32::BLACK,
                );
            }
        }
    }
}

/// A display's *Picture precision* (`deep.rs`): 8-bit (as always) or 16-bit.
/// A sub display is drawn at its display's, so has none of its own.
fn precision_row(ui: &mut Ui, d: &mut OutputConfig) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Picture precision");
        for p in crate::show::Precision::ALL {
            let r = ui
                .selectable_label(d.precision == p, p.label())
                .on_hover_text(match p {
                    crate::show::Precision::Sixteen => {
                        "Composite this display at 16 bits a channel, so dark gradients don't \
                         band through fades, the edge blend and the black-level lift, and send \
                         it to the monitor at 8 bits with a fine fixed dither. Films of more \
                         than 8 bits (ProRes, HEVC Main 10, DNxHR HQX, NotchLC, 16-bit image \
                         sequences) are decoded at 10 (with transparency, at 16): twice the memory and upload of 8-bit video, and the \
                         display's picture takes twice the graphics memory."
                    }
                    crate::show::Precision::SixteenTo10 => {
                        "As 16-bit, but sent to the monitor at 10 bits where the computer offers \
                         a 10-bit output for the window (else dithered to 8, as 16-bit). Only for \
                         a monitor or projector known to take 10 bits over its cable: the \
                         computer offers 10 bits whatever the cable carries, and its own step \
                         down to 8 may band."
                    }
                    _ => "Composite this display at 8 bits a channel, as always.",
                });
            stage_edit::note(
                ui,
                &format!("Displays ▸ {} ▸ Picture precision ▸ {}", d.name, p.label()),
                &r,
            );
            if r.clicked() {
                d.precision = p;
            }
        }
        if let crate::show::Precision::Other(_) = d.precision {
            ui.label(RichText::new(d.precision.label()).weak().small());
        }
    });
}

/// A display's *Dynamic range* (`deep.rs`): SDR (as always), HDR (PQ) or
/// HDR (HLG), offered at 16 bits only (greyed out with a hint otherwise),
/// with its SDR white in nits; and what its window shows of it (`shown`,
/// `render::output_hdr`), where it isn't plain SDR.
fn range_row(ui: &mut Ui, d: &mut OutputConfig, shown: Option<crate::deep::HdrShown>) {
    use crate::show::DynamicRange;
    let deep = d.precision.is_deep();
    ui.horizontal_wrapped(|ui| {
        ui.label("Dynamic range");
        for r in DynamicRange::ALL {
            let hint = match r {
                DynamicRange::HdrPq => {
                    "Send this display in HDR, BT.2100 PQ (HDR10): for an HDR monitor or \
                     projector, with the computer's HDR switched on. The picture's white is \
                     sent at the SDR white below; brighter is not made up. Where the computer \
                     offers no PQ output for the window, SDR is sent and this page says so."
                }
                DynamicRange::HdrHlg => {
                    "Send this display in HDR, BT.2100 HLG: for a monitor or projector that \
                     takes HLG (broadcast HDR). The picture's white is placed as an HLG \
                     monitor of 1000 nits shows the SDR white below (203 nits: 75% of the \
                     signal). Where the computer offers no HLG output, SDR is sent and this \
                     page says so."
                }
                _ => "Send this display in standard dynamic range, as always.",
            };
            let r_ = ui.add_enabled(deep, egui::Button::selectable(d.range == r, r.label()));
            let r_ = if deep {
                r_.on_hover_text(hint)
            } else {
                r_.on_disabled_hover_text(HDR_NEEDS_16_BITS)
            };
            stage_edit::note(
                ui,
                &format!("Displays ▸ {} ▸ Dynamic range ▸ {}", d.name, r.label()),
                &r_,
            );
            if r_.clicked() {
                d.range = r;
            }
        }
        if let crate::show::DynamicRange::Other(_) = d.range {
            ui.label(RichText::new(d.range.label()).weak().small());
        }
    });
    if !deep {
        ui.label(RichText::new(HDR_NEEDS_16_BITS).weak().small());
        return;
    }
    if d.range.is_hdr() {
        ui.horizontal(|ui| {
            ui.label("SDR white");
            let (lo, hi) = crate::show::SDR_WHITE_RANGE;
            // Kept in range for the control whatever the file says
            // (`within`, never a clamp of the file's).
            let mut nits = crate::show::sdr_white_nits(within(d.sdr_white, lo, hi));
            let r = ui
                .add(
                    egui::DragValue::new(&mut nits)
                        .range(lo..=hi)
                        .speed(1.0)
                        .suffix(" nits"),
                )
                .on_hover_text(
                    "How bright the picture's white is on the HDR monitor. 203 nits is \
                     ITU-R BT.2408's reference for SDR pictures in HDR.",
                );
            stage_edit::note(ui, &format!("Displays ▸ {} ▸ SDR white", d.name), &r);
            if r.changed() {
                d.sdr_white = nits;
            }
            let reset = ui.add_enabled(
                d.sdr_white != crate::show::SDR_WHITE,
                egui::Button::new("203"),
            );
            stage_edit::note(
                ui,
                &format!("Displays ▸ {} ▸ SDR white ▸ 203", d.name),
                &reset,
            );
            if reset.on_hover_text("Back to BT.2408's 203 nits.").clicked() {
                d.sdr_white = crate::show::SDR_WHITE;
            }
        });
    }
    if let Some(note) = shown.and_then(|s| s.note()) {
        let warn = shown.is_some_and(crate::deep::HdrShown::fell_back);
        let text = RichText::new(note).small();
        let r = ui.label(if warn {
            text.color(ui.visuals().warn_fg_color)
        } else {
            text.weak()
        });
        stage_edit::note(ui, &format!("Displays ▸ {} ▸ {note}", d.name), &r);
    }
}

/// Why *Dynamic range* is greyed out.
const HDR_NEEDS_16_BITS: &str =
    "HDR needs the picture at 16 bits: set Picture precision to 16-bit first.";

/// The black-level lift's row of the edge blend (`blend.rs`): how bright
/// the projector's black is, which raises the floor outside the fades to
/// match the overlap. Off (0) unless set.
/// Whether the black-level slider does anything: faded edges for it to
/// match, and no blend map (`EdgeBlend::lifts`).
fn black_level_usable(b: &crate::show::EdgeBlend) -> bool {
    !b.edges_off() && !b.has_map()
}

fn black_level_row(ui: &mut Ui, d: &mut OutputConfig) {
    ui.label("Black level");
    ui.horizontal(|ui| {
        let most = crate::show::MOST_BLACK * 100.0;
        // In percent of the projector's white; kept in range for the slider
        // whatever the file says (`within`, never a clamp of the file's).
        let mut pct = if d.blend.black.is_finite() {
            within(d.blend.black * 100.0, 0.0, most)
        } else {
            0.0
        };
        let usable = black_level_usable(&d.blend);
        let r = ui
            .add_enabled(
                usable,
                egui::Slider::new(&mut pct, 0.0..=most)
                    .fixed_decimals(2)
                    .suffix(" %"),
            )
            .on_hover_text(
                "In a dark scene the overlap is brighter than the rest: two projectors' black \
                 adds up. Set how bright this projector's black is (a share of its white) and \
                 the rest of its picture is lifted to match. Raise it until the band \
                 disappears on a black picture. Off at 0.",
            )
            .on_disabled_hover_text(if d.blend.has_map() {
                "Not with a blend map (camera alignment's): its overlap isn't a band the lift \
                 could stay out of"
            } else {
                "Set the width of an edge's fade first: the lift matches it"
            });
        stage_edit::note(ui, &format!("Displays ▸ {} ▸ Black level", d.name), &r);
        if r.changed() {
            d.blend.black = (pct / 100.0).max(0.0);
        }
        if d.blend.black > 0.0 {
            let off = ui.small_button("Off");
            stage_edit::note(
                ui,
                &format!("Displays ▸ {} ▸ Black level ▸ Off", d.name),
                &off,
            );
            if off.clicked() {
                d.blend.black = 0.0;
            }
        }
    });
    ui.end_row();
}

/// How far in from each edge a display fades to black, so projectors that
/// overlap don't show the overlap.
fn edge_blend_editor(ui: &mut Ui, d: &mut OutputConfig, size: (u32, u32)) {
    let open = !d.blend.is_off();
    egui::CollapsingHeader::new(if open { "Edge blend ●" } else { "Edge blend" })
        .id_salt(("edge_blend", d.id.0))
        .default_open(open)
        .show(ui, |ui| {
            let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
            egui::Grid::new(("blend", d.id.0))
                .num_columns(2)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    for (label, edge) in [("Left", 0usize), ("Right", 1), ("Top", 2), ("Bottom", 3)]
                    {
                        ui.label(label);
                        let full = if edge < 2 { w } else { h };
                        let slot = match edge {
                            0 => &mut d.blend.left,
                            1 => &mut d.blend.right,
                            2 => &mut d.blend.top,
                            _ => &mut d.blend.bottom,
                        };
                        let mut px = (*slot * full).round();
                        if ui
                            .add(
                                egui::DragValue::new(&mut px)
                                    .speed(1.0)
                                    .range(0.0..=full / 2.0)
                                    .fixed_decimals(0)
                                    .suffix(" px"),
                            )
                            .changed()
                        {
                            *slot = px / full;
                        }
                        ui.end_row();
                    }
                    ui.label("Gamma");
                    ui.add(
                        egui::DragValue::new(&mut d.blend.gamma)
                            .speed(0.01)
                            .range(1.0..=4.0)
                            .fixed_decimals(2),
                    )
                    .on_hover_text(
                        "The projector's gamma, which the fade allows for so the overlap \
                         comes out even. 2.2 suits most.",
                    );
                    ui.end_row();
                    black_level_row(ui, d);
                });
            if let Some(map) = d.blend.map.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(if map.is_kept() {
                        "A blend map this NewQ can't read (a later NewQ's) is kept as it was \
                         and written back, but not drawn here."
                            .to_string()
                    } else {
                        format!(
                            "Blend map ({} × {} points), from {}: it fades the overlap however \
                             it lies, as well as the edges above. No black-level lift with it.",
                            map.cols(),
                            map.rows(),
                            settings::ALIGN_CAMERA.path()
                        )
                    });
                    let r = ui.small_button("Remove");
                    stage_edit::note(
                        ui,
                        &format!("Displays ▸ {} ▸ Remove the blend map", d.name),
                        &r,
                    );
                    if r.clicked() {
                        d.blend.map = None;
                    }
                });
            }
            if let Some(light) = d.blend.light.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(if light.is_kept() {
                        "A brightness and colour match this NewQ can't read (a later NewQ's) is \
                         kept as it was and written back, but not drawn here."
                            .to_string()
                    } else {
                        let mut what = Vec::new();
                        if let Some(g) = light.gains() {
                            what.push(format!("a gain map ({} × {} points)", g.cols(), g.rows()));
                        }
                        if light.channels() != [1.0; 3] {
                            let c = light.channels();
                            what.push(format!(
                                "red, green and blue at {:.0}%, {:.0}%, {:.0}%",
                                c[0] * 100.0,
                                c[1] * 100.0,
                                c[2] * 100.0
                            ));
                        }
                        if light.matrix().is_some() {
                            what.push("a colour matrix".into());
                        }
                        if what.is_empty() {
                            what.push("nothing to change".into());
                        }
                        format!(
                            "Brightness and colour match, from {}: {}.",
                            settings::ALIGN_CAMERA.path(),
                            what.join(", ")
                        )
                    });
                    let r = ui.small_button("Remove");
                    stage_edit::note(
                        ui,
                        &format!(
                            "Displays ▸ {} ▸ Remove the brightness and colour match",
                            d.name
                        ),
                        &r,
                    );
                    if r.clicked() {
                        d.blend.light = None;
                    }
                });
            }
            ui.label(
                RichText::new(
                    "Fade the picture to black this far in from an edge, where another \
                     projector overlaps it. Use the width of the overlap. The preview \
                     doesn't show it: look at the screen.",
                )
                .weak()
                .small(),
            );
        });
}

/// The "Test pattern" checkbox and the choice of which of the patterns it
/// shows. Choosing one turns the pattern on.
fn pattern_picker(
    ui: &mut Ui,
    id: (&str, u64),
    on: &mut bool,
    kind: &mut PatternKind,
    number: &mut bool,
) {
    ui.checkbox(on, "Test pattern")
        .on_hover_text("Show a picture for lining the display up: choose which on the right");
    egui::ComboBox::from_id_salt(id)
        .selected_text(kind.label())
        .width(150.0)
        // All of them at once, without scrolling.
        .height(480.0)
        .show_ui(ui, |ui| {
            for k in PatternKind::ALL {
                if ui
                    .selectable_label(*kind == k, k.label())
                    .on_hover_text(k.description())
                    .clicked()
                {
                    *kind = k;
                    *on = true;
                }
            }
        })
        .response
        .on_hover_text(kind.description());
    ui.add_enabled(kind.draws_number(), egui::Checkbox::new(number, "Number"))
        .on_hover_text("Draw the display's number over the test pattern")
        .on_disabled_hover_text("This pattern has no room for the display's number");
}

/// For the tests: where a page's "+ Add" and its items are (`page_adds`).
fn note_page_add(ui: &Ui, path: &str, r: &egui::Response) {
    #[cfg(test)]
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(String, egui::Rect)>>(egui::Id::new("page_adds"))
            .push((path.to_string(), r.rect))
    });
    #[cfg(not(test))]
    let _ = (ui, path, r);
}

fn add_sub_display_menu(ui: &mut Ui, show: &Show, actions: &mut Vec<Action>) {
    for d in show.outputs.iter().filter(|o| !o.is_sub_display()) {
        let r = ui.button(&d.name);
        note_page_add(ui, &format!("Sub displays ▸ + Add ▸ {}", d.name), &r);
        if r.clicked() {
            actions.push(Action::AddSubDisplay(d.id));
            ui.close();
        }
    }
}

fn sub_displays_panel(ui: &mut Ui, show: &mut Show, st: &UiState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = ui
                .menu_button("+ Add", |ui| add_sub_display_menu(ui, show, actions))
                .response
                .on_hover_text("Add an area of a display that cues can be sent to");
            note_page_add(ui, "Sub displays ▸ + Add", &r);
        });
    });
    if !show.outputs.iter().any(|o| o.is_sub_display()) {
        ui.label(
            RichText::new(
                "Split a display into areas that each work like a display of their own: \
                 send cues to each, and shape each to fit its screen.",
            )
            .weak()
            .small(),
        );
        return;
    }
    // Everyone's areas, to draw the neighbours of the one being edited.
    let all: Vec<OutputConfig> = show
        .outputs
        .iter()
        .filter(|o| o.is_sub_display())
        .cloned()
        .collect();
    let displays: Vec<(OutputId, String)> = show
        .outputs
        .iter()
        .filter(|o| !o.is_sub_display())
        .map(|o| (o.id, o.name.clone()))
        .collect();
    for v in show.outputs.iter_mut().filter(|o| o.is_sub_display()) {
        let monitor = st.sub_monitors.get(&v.id).copied();
        let screen_size = sub_display_size(st, v.id);
        let parent = v
            .within
            .and_then(|w| displays.iter().find(|(id, _)| *id == w));
        let on = parent.map_or("no display", |(_, n)| n.as_str()).to_string();
        let state = v.within.and_then(|w| st.display_states.get(&w)).copied();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut v.name).desired_width(140.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("🗑")
                        .on_hover_text("Remove sub display")
                        .clicked()
                    {
                        actions.push(Action::RemoveOutput(v.id));
                    }
                });
            });
            egui::ComboBox::from_id_salt(("vd_parent", v.id.0))
                .width(ui.available_width() - 8.0)
                .selected_text(format!("Part of {on}"))
                .show_ui(ui, |ui| {
                    for (id, name) in &displays {
                        ui.selectable_value(&mut v.within, Some(*id), name);
                    }
                });
            let (w, h) = v.area.size_on(screen_size);
            let (status, color) = match state {
                Some(DisplayState::Connected(_)) => (format!("{w}×{h} px"), GO_GREEN),
                Some(DisplayState::Missing) => {
                    (format!("⚠ {on}'s monitor isn't connected"), STOP_RED)
                }
                Some(DisplayState::OnMainWindowDisplay(_)) => (
                    format!("⚠ {on} is on NewQ's own monitor, so this isn't covered"),
                    STOP_RED,
                ),
                _ => (format!("{on} has no monitor yet"), Color32::GRAY),
            };
            ui.label(RichText::new(status).color(color).small());
            ui.horizontal(|ui| {
                ui.checkbox(&mut v.enabled, "On");
                pattern_picker(
                    ui,
                    ("sub_pattern", v.id.0),
                    &mut v.test_pattern,
                    &mut v.pattern,
                    &mut v.pattern_number,
                );
            });
            let editing = st.area_edit == Some(v.id);
            ui.horizontal(|ui| {
                let label = if editing { "Done" } else { "Edit area…" };
                if ui
                    .selectable_label(editing, label)
                    .on_hover_text(
                        "Drag inside the area to move it and its corners to reshape it, on a \
                         picture of the whole display",
                    )
                    .clicked()
                {
                    actions.push(Action::EditArea((!editing).then_some(v.id)));
                }
                if v.area.as_rect().is_none()
                    && ui
                        .small_button("Make rectangle")
                        .on_hover_text("Square the area up to the rectangle around it")
                        .clicked()
                {
                    let [x, y, w, h] = v.area.bounds();
                    v.area = Corners::rect(x, y, w, h);
                }
            });
            if !editing {
                return;
            }
            area_editor(ui, v, &all, &on, monitor, screen_size, st);
        });
    }
}

/// A picture of a sub display's whole display, showing what is on it now,
/// with every sub display on it outlined and handles on the one being edited,
/// plus exact pixel fields.
fn area_editor(
    ui: &mut Ui,
    v: &mut OutputConfig,
    all: &[OutputConfig],
    display_name: &str,
    monitor: Option<usize>,
    screen_size: (u32, u32),
    st: &UiState,
) {
    let (sw, sh) = (screen_size.0 as f32, screen_size.1 as f32);
    let margin = 10.0;
    // The display's shape (a tall one narrower), at its size whatever is in
    // sight, so the handles don't move as the page scrolls.
    let width = ui
        .available_width()
        .min(ui.clip_rect().right() - ui.cursor().min.x);
    let space = preview::space_size(screen_size, width - 2.0 * margin, f32::INFINITY, 1.5);
    let (outer, _) = ui.allocate_exact_size(space + Vec2::splat(2.0 * margin), Sense::hover());
    let bars = outer.shrink(margin);
    let rect = preview::fit_picture(screen_size, bars);
    ui.painter().rect_filled(bars, 0.0, Color32::BLACK);
    if let Some(m) = monitor
        && let Some((_, groups)) = st.screens.get(&m)
    {
        ui.painter().add(preview::callback(
            rect,
            OutputPreview {
                groups: groups.clone(),
                slot: Slot::Screen,
                // A preview like any other: it gives way to the outputs.
                pace: preview_pace(st, crate::preview_pace::PreviewId::Area(m), m as u64),
            },
        ));
    }
    let to_screen = |c: [f32; 2]| rect.min + Vec2::new(c[0] * rect.width(), c[1] * rect.height());
    for other in all.iter().filter(|o| o.id != v.id && o.within == v.within) {
        let p = other.area.0.map(to_screen);
        for i in 0..4 {
            ui.painter().line_segment(
                [p[i], p[(i + 1) % 4]],
                Stroke::new(1.0, Color32::from_gray(140)),
            );
        }
        let centre = p.iter().fold(Vec2::ZERO, |a, q| a + q.to_vec2()) / 4.0;
        let label = ui.painter().layout_no_wrap(
            other.name.clone(),
            egui::FontId::proportional(12.0),
            Color32::from_gray(200),
        );
        let at = egui::Rect::from_center_size(centre.to_pos2(), label.size());
        ui.painter()
            .rect_filled(at.expand(3.0), 3.0, Color32::from_black_alpha(180));
        ui.painter().galley(at.min, label, Color32::from_gray(200));
    }
    area_handles(ui, rect, v.id, &mut v.area, &st.handle_sel);
    if !v.area.is_convex() {
        ui.label(
            RichText::new("⚠ Corners cross or fold in; the picture will look wrong.")
                .color(STOP_RED)
                .small(),
        );
    }
    if monitor.is_none() {
        ui.label(
            RichText::new(format!(
                "Pixels assume {}×{} until {} is connected.",
                screen_size.0, screen_size.1, display_name
            ))
            .weak()
            .small(),
        );
    }
    let px = |v: f32, axis: usize| v * if axis == 0 { sw } else { sh };
    let frac = |p: f32, axis: usize| p / if axis == 0 { sw } else { sh };
    egui::Grid::new(("area", v.id.0))
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| match v.area.as_rect() {
            Some([x, y, w, h]) => {
                let mut r = [px(x, 0), px(y, 1), px(w, 0), px(h, 1)];
                let mut changed = false;
                for (row, label) in [(0, "Position"), (2, "Size")] {
                    ui.label(label);
                    for axis in 0..2 {
                        let i = row + axis;
                        let max = if row == 0 {
                            [sw, sh][axis] - 1.0
                        } else {
                            [sw, sh][axis] - r[axis]
                        };
                        let prefix = ["X ", "Y ", "W ", "H "][i];
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut r[i])
                                    .speed(1.0)
                                    .range(if row == 0 { 0.0 } else { 1.0 }..=max)
                                    .fixed_decimals(0)
                                    .prefix(prefix)
                                    .suffix(" px"),
                            )
                            .changed();
                    }
                    ui.end_row();
                }
                if changed {
                    // Keep it on the display when the position grows.
                    r[2] = r[2].min(sw - r[0]).max(1.0);
                    r[3] = r[3].min(sh - r[1]).max(1.0);
                    v.area =
                        Corners::rect(frac(r[0], 0), frac(r[1], 1), frac(r[2], 0), frac(r[3], 1));
                }
            }
            None => {
                for (i, label) in Corners::LABELS.iter().enumerate() {
                    ui.label(*label);
                    for axis in 0..2 {
                        let mut p = px(v.area.0[i][axis], axis);
                        if ui
                            .add(
                                egui::DragValue::new(&mut p)
                                    .speed(1.0)
                                    .range(0.0..=[sw, sh][axis])
                                    .fixed_decimals(0)
                                    .prefix(if axis == 0 { "X " } else { "Y " })
                                    .suffix(" px"),
                            )
                            .changed()
                        {
                            v.area.0[i][axis] = frac(p, axis);
                        }
                    }
                    ui.end_row();
                }
            }
        });
}

/// Corner-pin (keystone) controls for one output.
fn corner_pin_editor(ui: &mut Ui, out: &mut OutputConfig, st: &UiState, actions: &mut Vec<Action>) {
    let editing = st.geometry_edit == Some(out.id);
    ui.horizontal(|ui| {
        let label = if editing { "Done" } else { "Corner pin…" };
        if ui
            .selectable_label(editing, label)
            .on_hover_text(
                "Keystone the picture to fit the screen: drag the four corners on this \
                 output's preview. Turn on Test pattern to line it up on the real screen.",
            )
            .clicked()
        {
            actions.push(Action::EditGeometry((!editing).then_some(out.id)));
        }
        if out.mesh.is_some() || !out.corners.is_identity() {
            ui.label(
                RichText::new(if out.mesh.is_some() {
                    "meshed"
                } else {
                    "pinned"
                })
                .color(PLAYHEAD)
                .small(),
            );
            if ui
                .small_button("Reset")
                .on_hover_text("Back to the full screen")
                .clicked()
            {
                out.corners = Corners::default();
                out.mesh = None;
                st.handle_sel.set(None);
            }
        }
    });
    if !editing {
        return;
    }
    ui.horizontal(|ui| {
        let meshed = out.mesh.is_some();
        if ui
            .selectable_label(!meshed, "4 corners")
            .on_hover_text("Keystone: four corners, straight edges")
            .clicked()
            && meshed
        {
            if let Some(m) = out.mesh.take() {
                out.corners = Corners(m.corners());
            }
            st.handle_sel.set(None);
        }
        if ui
            .selectable_label(meshed, "Mesh")
            .on_hover_text(
                "A grid of points for walls and screens that aren't flat or square: curves, \
                 corners, columns. Starts as the shape the four corners make now.",
            )
            .clicked()
            && !meshed
        {
            let h = crate::gpu::corner_pin(&out.corners.0);
            out.mesh = Some(Mesh::from_pin(3, 3, |u, v| crate::gpu::project(&h, u, v)));
            st.handle_sel.set(None);
        }
    });
    if let Some(mesh) = out.mesh.as_mut() {
        mesh_editor(ui, out.id, mesh, st);
        return;
    }
    if !out.corners.is_convex() {
        ui.label(
            RichText::new("⚠ Corners cross or fold in; the picture will look wrong.")
                .color(STOP_RED)
                .small(),
        );
    }
    // In pixels of the output's own display or sub display.
    let size = st
        .previews
        .iter()
        .find(|p| p.id == out.id)
        .map_or((1920, 1080), |p| p.canvas);
    let size = [size.0.max(1) as f32, size.1.max(1) as f32];
    egui::Grid::new(("corners", out.id.0))
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (i, label) in Corners::LABELS.iter().enumerate() {
                ui.label(*label);
                #[allow(clippy::needless_range_loop)]
                for axis in 0..2 {
                    let mut px = (out.corners.0[i][axis] * size[axis]).round();
                    if ui
                        .add(
                            egui::DragValue::new(&mut px)
                                .speed(1.0)
                                .range(-0.5 * size[axis]..=1.5 * size[axis])
                                .fixed_decimals(0)
                                .prefix(if axis == 0 { "X " } else { "Y " })
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        out.corners.0[i][axis] = px / size[axis];
                    }
                }
                ui.end_row();
            }
        });
}

/// Controls for a mesh warp on display `id` (its own, or a mapped
/// projector's fine-tune): how many lines, removing one, and the exact place
/// of the selected point. (A point is added by Ctrl-clicking the preview.)
fn mesh_editor(ui: &mut Ui, id: OutputId, mesh: &mut Mesh, st: &UiState) {
    let size = st
        .previews
        .iter()
        .find(|p| p.id == id)
        .map_or((1920, 1080), |p| p.canvas);
    let size = [size.0.max(1) as f32, size.1.max(1) as f32];
    let (mut cols, mut rows) = (mesh.cols(), mesh.rows());
    egui::Grid::new(("mesh", id.0))
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Grid");
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut cols)
                        .range(crate::mesh::MIN_LINES..=crate::mesh::MAX_LINES)
                        .suffix(" columns"),
                );
                ui.label("×");
                ui.add(
                    egui::DragValue::new(&mut rows)
                        .range(crate::mesh::MIN_LINES..=crate::mesh::MAX_LINES)
                        .suffix(" rows"),
                );
            });
            ui.end_row();
        });
    if (cols, rows) != (mesh.cols(), mesh.rows()) {
        *mesh = mesh.resampled(cols, rows);
        st.handle_sel.set(None);
    }
    let cols = mesh.cols();
    let selected = st
        .selected_handle()
        .filter(|s| s.quad == Quad::Mesh(id))
        .and_then(|s| s.corner)
        .filter(|k| *k < mesh.points.len());
    match selected {
        Some(k) => {
            let (col, row) = (k % cols, k / cols);
            ui.separator();
            ui.label(format!("Point at column {}, row {}", col + 1, row + 1));
            ui.horizontal(|ui| {
                #[allow(clippy::needless_range_loop)]
                for axis in 0..2 {
                    let mut px = (mesh.points[k][axis] * size[axis]).round();
                    if ui
                        .add(
                            egui::DragValue::new(&mut px)
                                .speed(1.0)
                                .range(-0.5 * size[axis]..=1.5 * size[axis])
                                .fixed_decimals(0)
                                .prefix(if axis == 0 { "X " } else { "Y " })
                                .suffix(" px"),
                        )
                        .changed()
                    {
                        mesh.points[k][axis] = px / size[axis];
                    }
                }
                let edge_col = col == 0 || col == cols - 1;
                let edge_row = row == 0 || row == mesh.rows() - 1;
                if ui
                    .add_enabled(!edge_col, egui::Button::new("Remove column"))
                    .on_disabled_hover_text("The outer columns stay")
                    .clicked()
                {
                    mesh.remove_column(col);
                    st.handle_sel.set(None);
                } else if ui
                    .add_enabled(!edge_row, egui::Button::new("Remove row"))
                    .on_disabled_hover_text("The outer rows stay")
                    .clicked()
                {
                    mesh.remove_row(row);
                    st.handle_sel.set(None);
                }
            });
        }
        None => {
            ui.label(
                RichText::new(
                    "Drag the points on the preview (Shift = fine). Ctrl-click the preview to \
                     add a point exactly there. Click a point to see its place, remove its \
                     line or move it with the arrow keys.",
                )
                .weak()
                .small(),
            );
        }
    }
    if ui
        .add_enabled(!mesh.is_flat(), egui::Button::new("Flatten").small())
        .on_hover_text("Put every point back where its lines cross, keeping the grid")
        .clicked()
    {
        mesh.flatten();
    }
}

/// A mapped projector's display `id`: its projector's fine-tune
/// (`Projector::fine`, the mesh the window bends its mapped picture by),
/// which the preview's handles, the arrow keys and `mesh_editor` edit in
/// place of the display's own mesh. None for any other display.
fn fine_tune_of(show: &mut Show, id: OutputId) -> Option<&mut Option<Mesh>> {
    let p = show.mapped_projector(id)?.id;
    show.projector_mut(p).map(|p| &mut p.fine)
}

/// The fine-tune of a mapped projector whose display is `id`: the display
/// mesh editor (`mesh_editor`, the preview's handles, the arrow keys)
/// pointed at `Projector::fine`. *Fine-tune…* starts it as a flat 3 × 3
/// grid; one left flat is no fine-tune (`Action::EditGeometry`), so
/// nothing is written for it. For the Displays page and the 3D stage's
/// Projectors tab.
fn fine_tune_editor(
    ui: &mut Ui,
    id: OutputId,
    name: &str,
    fine: &mut Option<Mesh>,
    st: &UiState,
    actions: &mut Vec<Action>,
) {
    let editing = st.geometry_edit == Some(id);
    ui.horizontal(|ui| {
        let label = if editing { "Done" } else { "Fine-tune…" };
        let r = ui.selectable_label(editing, label).on_hover_text(
            "Bend the mapped picture a little to meet the real screen: drag the points on \
             this display's preview. The 3D stage still decides where the picture goes; this \
             is for the last few pixels.",
        );
        stage_edit::note(ui, &format!("Displays ▸ {name} ▸ Fine-tune"), &r);
        if r.clicked() {
            if !editing && fine.is_none() {
                *fine = Some(Mesh::from_pin(3, 3, |u, v| [u, v]));
            }
            actions.push(Action::EditGeometry((!editing).then_some(id)));
        }
        if fine.as_ref().is_some_and(|m| !m.is_flat()) {
            ui.label(RichText::new("fine-tuned").color(PLAYHEAD).small());
            let r = ui
                .small_button("Reset")
                .on_hover_text("Back to the picture as the 3D stage maps it");
            stage_edit::note(ui, &format!("Displays ▸ {name} ▸ Fine-tune ▸ Reset"), &r);
            if r.clicked() {
                *fine = if editing {
                    Some(Mesh::from_pin(3, 3, |u, v| [u, v]))
                } else {
                    None
                };
                st.handle_sel.set(None);
            }
        }
    });
    if editing && let Some(mesh) = fine.as_mut() {
        mesh_editor(ui, id, mesh, st);
    }
}

/// One slide as the slide show panel lists it.
struct SlideRow {
    id: CueId,
    name: String,
    fade: f64,
    duration: f64,
    own_fade: bool,
    own_duration: bool,
    armed: bool,
}

struct SlideRows {
    rows: Vec<SlideRow>,
    length: f64,
}

/// One child of a timeline group, for the timeline editor.
struct TimelineRow {
    id: CueId,
    label: String,
    pre_wait: f64,
    /// How long it plays; None if it never ends or isn't known.
    duration: Option<f64>,
    armed: bool,
    colour: Option<[u8; 3]>,
}

/// The children of the timeline group at `idx` (not a slide show), or None.
fn timeline_rows(show: &Show, idx: usize, engine: &mut Engine) -> Option<Vec<TimelineRow>> {
    let CueKind::Group(g) = &show.cues[idx].kind else {
        return None;
    };
    if g.slides.is_some() || g.mode != GroupMode::Timeline {
        return None;
    }
    let id = show.cues[idx].id;
    let rows = show
        .children(id)
        .iter()
        .filter(|c| c.parent == Some(id))
        .map(|c| TimelineRow {
            id: c.id,
            label: format!("{} {}", c.kind.cue_type().icon(), c.name),
            pre_wait: c.pre_wait,
            duration: engine.cue_duration(show, c).flatten(),
            armed: c.armed,
            colour: c.color.map(|k| k.rgb()),
        })
        .collect();
    Some(rows)
}

/// How many seconds the timeline editor covers: to the end of the last bar,
/// with room for an open-ended one to show.
fn timeline_span(rows: &[TimelineRow]) -> f64 {
    let end = rows
        .iter()
        .map(|r| r.pre_wait + r.duration.unwrap_or(OPEN_BAR))
        .fold(0.0, f64::max);
    (end * 1.1).max(1.0)
}

/// How wide, in seconds, a bar with no known length is drawn.
const OPEN_BAR: f64 = 3.0;

/// A round step between ruler marks, so that about `marks` fit in `span`.
fn timeline_step(span: f64, marks: f64) -> f64 {
    let raw = span / marks.max(1.0);
    let base = 10f64.powf(raw.max(1e-3).log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if base * m >= raw {
            return base * m;
        }
    }
    base * 10.0
}

/// Where a bar dragged by `dx` points from where it was is, in seconds
/// within the group: to a hundredth, and never before the start.
fn dragged_pre_wait(origin: f64, dx: f32, pixels_per_second: f32) -> f64 {
    let t = origin + f64::from(dx) / f64::from(pixels_per_second.max(1e-3));
    (t.max(0.0) * 100.0).round() / 100.0
}

/// A bar for each child of a timeline group, laid out in time. Drag a bar
/// to move the cue (its pre-wait is its start); the line is where the group
/// has got to while it plays.
fn timeline_panel(ui: &mut Ui, rows: &[TimelineRow], at: Option<f64>, actions: &mut Vec<Action>) {
    ui.add_space(6.0);
    ui.label(RichText::new("Timeline").strong());
    if rows.is_empty() {
        ui.label(RichText::new("Nothing in the group yet.").weak());
        return;
    }
    let span = timeline_span(rows).max(at.unwrap_or(0.0));
    let label_w = 130.0;
    let row_h = 20.0;
    let width = (ui.available_width() - label_w - 8.0).max(100.0);
    let pps = width as f64 / span;
    let ruler_h = 16.0;
    let (area, _) = ui.allocate_exact_size(
        Vec2::new(label_w + width, ruler_h + row_h * rows.len() as f32),
        egui::Sense::hover(),
    );
    let x0 = area.left() + label_w;
    let painter = ui.painter_at(area);
    let weak = ui.visuals().weak_text_color();
    let step = timeline_step(span, width as f64 / 70.0);
    let mut t = 0.0;
    while t <= span {
        let x = x0 + (t * pps) as f32;
        painter.line_segment(
            [
                egui::pos2(x, area.top() + ruler_h - 4.0),
                egui::pos2(x, area.bottom()),
            ],
            egui::Stroke::new(0.5, weak.gamma_multiply(0.4)),
        );
        painter.text(
            egui::pos2(x + 2.0, area.top()),
            egui::Align2::LEFT_TOP,
            fmt_time(t),
            egui::FontId::proportional(10.0),
            weak,
        );
        t += step;
    }
    for (i, r) in rows.iter().enumerate() {
        let top = area.top() + ruler_h + row_h * i as f32;
        painter.text(
            egui::pos2(area.left(), top + row_h / 2.0),
            egui::Align2::LEFT_CENTER,
            &r.label,
            egui::FontId::proportional(12.0),
            if r.armed {
                ui.visuals().text_color()
            } else {
                weak
            },
        );
        let len = r.duration.unwrap_or(OPEN_BAR);
        let rect = egui::Rect::from_min_size(
            egui::pos2(x0 + (r.pre_wait * pps) as f32, top + 2.0),
            Vec2::new(((len * pps) as f32).max(4.0), row_h - 4.0),
        );
        let resp = ui.interact(
            rect,
            ui.id().with(("timeline_bar", r.id.0)),
            egui::Sense::click_and_drag(),
        );
        let base = r
            .colour
            .map_or(GO_GREEN, |[a, b, c]| Color32::from_rgb(a, b, c));
        let fill = if r.armed {
            base
        } else {
            base.gamma_multiply(0.35)
        };
        painter.rect_filled(
            rect,
            3.0,
            fill.gamma_multiply(if resp.hovered() || resp.dragged() {
                1.0
            } else {
                0.8
            }),
        );
        if r.duration.is_none() {
            // Never ends, or isn't known: the bar fades out.
            painter.text(
                rect.right_center() - Vec2::new(4.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                "→",
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            );
        }
        let key = ui.id().with(("timeline_origin", r.id.0));
        if resp.drag_started() {
            ui.data_mut(|d| d.insert_temp(key, r.pre_wait));
        }
        if resp.dragged() {
            let origin = ui.data(|d| d.get_temp::<f64>(key)).unwrap_or(r.pre_wait);
            let (down, now) = ui.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos()));
            if let (Some(down), Some(now)) = (down, now) {
                let t = dragged_pre_wait(origin, now.x - down.x, pps as f32);
                if (t - r.pre_wait).abs() > 1e-9 {
                    actions.push(Action::SetPreWait(r.id, t));
                }
            }
        }
        resp.on_hover_text(format!(
            "Starts at {}{}. Drag to move.",
            fmt_time(r.pre_wait),
            r.duration
                .map_or(String::new(), |d| format!(", lasts {}", fmt_time(d)))
        ));
    }
    if let Some(e) = at {
        let x = x0 + (e * pps) as f32;
        painter.line_segment(
            [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())],
            egui::Stroke::new(1.5, PLAYHEAD),
        );
    }
}

/// The slides of the slide show at `idx`, if that is one.
fn slide_rows(show: &Show, idx: usize) -> Option<SlideRows> {
    let CueKind::Group(g) = &show.cues[idx].kind else {
        return None;
    };
    let d = g.slides?;
    let id = show.cues[idx].id;
    let rows = show
        .children(id)
        .iter()
        .filter_map(|c| match &c.kind {
            CueKind::Image(m) => Some(SlideRow {
                id: c.id,
                name: c.name.clone(),
                fade: m.slide_fade.unwrap_or(d.fade),
                duration: m.slide_duration.unwrap_or(d.duration),
                own_fade: m.slide_fade.is_some(),
                own_duration: m.slide_duration.is_some(),
                armed: c.armed,
            }),
            _ => None,
        })
        .collect();
    Some(SlideRows {
        rows,
        length: show.slides_length(id),
    })
}

/// The slide show's settings and its slides, each with its own fade and
/// duration if it has been given any.
fn slides_panel(
    ui: &mut Ui,
    group: CueId,
    d: &mut SlideShow,
    list: &SlideRows,
    actions: &mut Vec<Action>,
) {
    ui.separator();
    ui.label(RichText::new("Slide show").strong());
    egui::Grid::new("slide_defaults")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Advance");
            egui::ComboBox::from_id_salt("slide_advance")
                .selected_text(match d.advance {
                    Advance::Automatic => "Automatically",
                    Advance::OnGo => "On GO",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.advance, Advance::Automatic, "Automatically")
                        .on_hover_text("Each slide is shown for its duration, then the next fades in");
                    ui.selectable_value(&mut d.advance, Advance::OnGo, "On GO")
                        .on_hover_text(
                            "A speaker steps through it: GO or the remote's forward button shows the next slide, back shows the one before",
                        );
                });
            ui.end_row();
            ui.label("Fade");
            secs(ui, &mut d.fade)
                .on_hover_text("How long each slide takes to fade in over the last");
            ui.end_row();
            if d.advance == Advance::Automatic {
                ui.label("Duration");
                secs(ui, &mut d.duration).on_hover_text(
                    "How long each slide is shown in full before the next starts to fade in",
                );
                ui.end_row();
            }
        });
    let on_go = d.advance == Advance::OnGo;
    ui.horizontal(|ui| {
        if ui.button("Add images…").clicked() {
            actions.push(Action::AskSlides(Some(group)));
        }
        if ui
            .button("From PowerPoint…")
            .on_hover_text("Add the slides of a presentation, with the file's own timing")
            .clicked()
        {
            actions.push(Action::AskDeck(Some(group)));
        }
        ui.label(
            RichText::new(if on_go {
                format!("{} slides, stepped with GO", list.rows.len())
            } else {
                format!(
                    "{} slides, {} in all",
                    list.rows.len(),
                    fmt_time(list.length)
                )
            })
            .weak(),
        );
    });
    ui.label(
        RichText::new(if on_go {
            "GO (or the remote's forward button, or the Right arrow in show mode) shows the next \
             slide; Back or the Left arrow shows the one before. After the last slide, GO goes \
             on to the next cue. Change a slide's fade to give it its own (shown in yellow)."
        } else {
            "Change a slide's fade or duration to give it its own (shown in yellow); \
             Reset puts it back to the show's."
        })
        .weak()
        .small(),
    );
    egui::Grid::new("slides")
        .num_columns(6)
        .spacing([8.0, 4.0])
        .striped(true)
        .show(ui, |ui| {
            ui.label(RichText::new("Slide").weak());
            ui.label(RichText::new("Fade").weak());
            ui.label("");
            ui.label(if on_go {
                RichText::new("")
            } else {
                RichText::new("Duration").weak()
            });
            ui.label("");
            ui.label("");
            ui.end_row();
            let last = list.rows.len().saturating_sub(1);
            for (n, r) in list.rows.iter().enumerate() {
                let name = RichText::new(format!("{}. {}", n + 1, r.name));
                if ui
                    .selectable_label(false, if r.armed { name } else { name.weak() })
                    .clicked()
                {
                    actions.push(Action::Select(r.id));
                }
                for (field, value, own) in [
                    (SlideField::Fade, r.fade, r.own_fade),
                    (SlideField::Duration, r.duration, r.own_duration),
                ] {
                    if on_go && field == SlideField::Duration {
                        ui.label("");
                        ui.label("");
                        continue;
                    }
                    let mut v = value;
                    let mut edit = egui::DragValue::new(&mut v)
                        .speed(0.05)
                        .range(0.0..=3600.0)
                        .fixed_decimals(2)
                        .suffix(" s");
                    if own {
                        edit = edit.custom_formatter(|n, _| format!("{n:.2} s"));
                    }
                    let resp = if own {
                        ui.scope(|ui| {
                            ui.visuals_mut().widgets.inactive.fg_stroke.color = PLAYHEAD;
                            ui.visuals_mut().widgets.hovered.fg_stroke.color = PLAYHEAD;
                            ui.add(edit)
                        })
                        .inner
                    } else {
                        ui.add(edit)
                    };
                    if resp.changed() {
                        actions.push(Action::SetSlide(r.id, field, Some(v)));
                    }
                    if own {
                        if ui
                            .small_button("Reset")
                            .on_hover_text("Use the show's")
                            .clicked()
                        {
                            actions.push(Action::SetSlide(r.id, field, None));
                        }
                    } else {
                        ui.label("");
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(n > 0, egui::Button::new("Up").small())
                        .clicked()
                    {
                        actions.push(Action::MoveSlide(r.id, -1));
                    }
                    if ui
                        .add_enabled(n < last, egui::Button::new("Down").small())
                        .clicked()
                    {
                        actions.push(Action::MoveSlide(r.id, 1));
                    }
                    if ui
                        .small_button("Remove")
                        .on_hover_text("Remove this slide")
                        .clicked()
                    {
                        actions.push(Action::RemoveSlide(r.id));
                    }
                });
                ui.end_row();
            }
        });
}

fn secs(ui: &mut Ui, v: &mut f64) -> egui::Response {
    ui.add(
        egui::DragValue::new(v)
            .speed(0.05)
            .range(0.0..=36_000.0)
            .fixed_decimals(2)
            .suffix(" s"),
    )
}

fn db_slider(ui: &mut Ui, v: &mut f32) -> egui::Response {
    ui.add(
        egui::Slider::new(v, MIN_DB..=12.0)
            .suffix(" dB")
            .fixed_decimals(1)
            .custom_formatter(|v, _| {
                if v <= MIN_DB as f64 {
                    "-∞".into()
                } else {
                    format!("{v:.1}")
                }
            }),
    )
}

fn cue_picker(
    ui: &mut Ui,
    id_salt: &str,
    candidates: &[(CueId, String)],
    target: &mut Option<CueId>,
    none_label: &str,
) {
    let selected = target
        .and_then(|t| candidates.iter().find(|c| c.0 == t))
        .map(|c| c.1.clone())
        .unwrap_or_else(|| none_label.to_string());
    egui::ComboBox::from_id_salt(id_salt)
        .width(260.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(target, None, none_label);
            for (id, label) in candidates {
                ui.selectable_value(target, Some(*id), label);
            }
        });
}

/// The inspector of the selected cue, in tabs (`inspector::panel`). With
/// several cues picked, whatever is changed in it is made in the others too
/// (`bulk_edit`).
fn inspector(
    ui: &mut Ui,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
) {
    let picked = st.selection(show);
    let primary = st
        .selected
        .and_then(|id| show.cue(id))
        .filter(|_| picked.len() > 1)
        .cloned();
    inspector::panel(ui, show, engine, st, actions, picked.len());
    if let Some(before) = primary
        && user_touched(ui)
    {
        spread_edit(show, &before, &picked);
    }
}

/// Make in the other `picked` cues what was changed in `before`'s cue since.
/// Whether the user did something this frame. Only what the user did is made
/// in the other cues picked: on a frame with no pointer press, key, typing,
/// paste or scroll, a change the inspector made by itself (a value tidied as
/// it is drawn) stays in the one cue.
fn user_touched(ui: &Ui) -> bool {
    ui.ctx().input(|i| {
        i.pointer.any_down()
            || i.pointer.any_released()
            || i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::MouseWheel { .. }
                )
            })
    })
}

fn spread_edit(show: &mut Show, before: &Cue, picked: &[CueId]) {
    let Some(after) = show.cue(before.id) else {
        return;
    };
    // The change is worked out once; on most frames there is none.
    let Some(change) = crate::bulk_edit::diff(before, after) else {
        return;
    };
    let others: std::collections::HashSet<CueId> = picked
        .iter()
        .copied()
        .filter(|&id| id != before.id)
        .collect();
    for cue in show.cues.iter_mut().filter(|c| others.contains(&c.id)) {
        if let Some(changed) = change.apply(cue) {
            *cue = changed;
        }
    }
}

/// Why an entered group's own Continue is greyed.
const ENTER_CONTINUE_WORDS: &str =
    "Not followed in \"Start first and enter\": each child's own continue is.";

/// A cue's place in a "start first and enter" group, for its Continue row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enter {
    No,
    /// The group itself: its own continue isn't followed.
    Group,
    /// One of its children: its continue is followed, as GO goes.
    Child,
}

/// A looping playlist, in words (the inspector's tick and its line).
const GROUP_LOOP_WORDS: &str =
    "After the last child the group starts again from the first, until it is stopped.";
/// A shuffled playlist, in words.
const GROUP_SHUFFLE_WORDS: &str = "The children play in a new order each time the group starts \
     (and each time a loop goes round); the same child never plays twice in a row.";
/// A random group that doesn't repeat, in words.
const GROUP_NO_REPEAT_WORDS: &str =
    "Each child is picked once before any is picked again, never the same twice in a row.";

/// What the inspector's form picks from, worked out from the show before the
/// cue is taken out of it, so that the same form draws a template (which
/// isn't in the cue list).
struct FormCx {
    /// The timeline whose tracks are on screen (a group's "Open" button is moot there).
    open_on: Option<crate::timeline::TimelineKey>,
    ws_chosen: bool,
    media_cues: Vec<(CueId, String)>,
    /// The other cues with a picture: what a track matte can be.
    picture_cues: Vec<(CueId, String)>,
    /// A fade cue whose target is a shader cue: that shader's parameters (as
    /// last read) and the values the cue gives them, to fade them.
    fade_shader: Option<(
        Vec<crate::show::shader::ParamDecl>,
        std::collections::BTreeMap<String, ParamValue>,
    )>,
    outputs: Vec<(OutputId, String)>,
    mapped_outputs: Vec<(OutputId, String)>,
    screen_choices: screen_cue::Choices,
    audio_outputs: Vec<(AudioOutputId, String)>,
    show_buses: Vec<(BusId, String, usize)>,
    cue_rooms: Vec<(BusId, Vec<crate::show::Speaker>)>,
    place_now: Option<crate::show::Place>,
    fade_room: Option<(Vec<crate::show::Speaker>, crate::show::Place)>,
    /// Only a control cue picks from the other cues.
    show_cues: Vec<(CueId, String)>,
    /// The show's variant sets (a Set variant control cue picks from them).
    variant_sets: Vec<crate::show::VariantSet>,
    slide_rows: Option<SlideRows>,
    in_slides: bool,
    /// A group: the child it plays next ("3 · Name"), when that is known.
    group_next: Option<String>,
    /// Its place in a "start first and enter" group.
    enter: Enter,
    /// Drawing a cue template (Settings ▸ Show ▸ Cue templates): what is a
    /// cue's own (its number, file, target and the triggers that fire it
    /// alone) isn't shown, nor what acts on a cue in the list.
    template: bool,
}

impl FormCx {
    /// For the cue at `idx` of the show (None: a template of `cue`'s kind,
    /// which no cue is).
    fn of(
        ui: &Ui,
        show: &Show,
        engine: &mut Engine,
        st: &mut UiState,
        cue: &Cue,
        idx: Option<usize>,
    ) -> FormCx {
        let template = idx.is_none();
        let fade_shader = match &cue.kind {
            CueKind::Fade(f) if !template => {
                f.target
                    .and_then(|t| show.cue(t))
                    .and_then(|t| match &t.kind {
                        CueKind::Shader(s) => Some((
                            st.shader_looks.decls(&s.media.file, ui.ctx()),
                            s.params.clone(),
                        )),
                        _ => None,
                    })
            }
            _ => None,
        };
        // Displays first (canvases among them), then sub displays with the
        // display they are part of, then mapped projectors' displays, which take
        // no cues (offered greyed, so a cue already sent to one can be seen).
        let unmapped = |o: &&OutputConfig| show.mapped_projector(o.id).is_none();
        let outputs: Vec<(OutputId, String)> = show
            .outputs
            .iter()
            .filter(|o| !o.is_sub_display() && show.part_of(o.id).is_none())
            .filter(unmapped)
            .chain(show.outputs.iter().filter(|o| o.is_sub_display()))
            .map(|o| (o.id, display_label(show, o.id)))
            .collect();
        let mapped_outputs: Vec<(OutputId, String)> = show
            .outputs
            .iter()
            .filter(|o| show.mapped_projector(o.id).is_some())
            .map(|o| (o.id, display_label(show, o.id)))
            .collect();
        // The buses placed in the room, with their speakers; where the selected
        // cue's sound is now; and a fade cue's target's speakers and own place.
        let cue_rooms: Vec<(BusId, Vec<crate::show::Speaker>)> = show
            .audio_buses
            .iter()
            .filter_map(|b| {
                show.room_of(b.id)
                    .map(|(_, sp)| (b.id, sp.into_iter().cloned().collect()))
            })
            .collect();
        // (Asked as often as the preview governor lets the plan draw anew.)
        let placed = cue
            .kind
            .media()
            .and_then(|m| m.audio_bus)
            .is_some_and(|b| cue_rooms.iter().any(|r| r.0 == b));
        let place_now = if placed && !template {
            let id = cue.id;
            room_audio::live_place(ui, st, id, || engine.place_now(show, id))
        } else {
            None
        };
        let fade_room = match &cue.kind {
            CueKind::Fade(f) if f.bus.is_none() => f
                .target
                .and_then(|t| show.cue(t))
                .and_then(|t| t.kind.media())
                .and_then(|m| {
                    let sp = cue_rooms.iter().find(|r| Some(r.0) == m.audio_bus)?;
                    Some((sp.1.clone(), m.place.unwrap_or_default()))
                }),
            _ => None,
        };
        let cue_list = |keep: &dyn Fn(&Cue) -> bool| -> Vec<(CueId, String)> {
            if template {
                return Vec::new();
            }
            show.cues
                .iter()
                .filter(|c| keep(c))
                .map(|c| (c.id, cue_label(c)))
                .collect()
        };
        FormCx {
            open_on: timeline::workspace::showing(show, engine, st),
            ws_chosen: timeline::workspace::chosen(st),
            media_cues: cue_list(&|c| {
                c.kind.media().is_some() || matches!(c.kind, CueKind::Group(_))
            }),
            // (Not one that takes this cue as its own matte: two cues can't
            // be each other's.)
            picture_cues: cue_list(&|c| {
                c.id != cue.id
                    && c.kind.media().is_some()
                    && !show.matte_would_cycle(cue.id, c.id)
                    && crate::show::props::parts_of(c.kind.cue_type())
                        .contains(&crate::show::props::Part::Geometry)
                    && !matches!(c.kind, CueKind::Fade(_))
            }),
            fade_shader,
            outputs,
            mapped_outputs,
            // The screens a screen cue can move, and where each is (mapping plan 4.2).
            screen_choices: screen_cue::Choices::of(
                show,
                engine,
                if template { None } else { Some(cue.id) },
            ),
            audio_outputs: show
                .audio_outputs
                .iter()
                .map(|o| (o.id, o.name.clone()))
                .collect(),
            show_buses: show
                .audio_buses
                .iter()
                .map(|b| (b.id, b.name.clone(), b.width()))
                .collect(),
            cue_rooms,
            place_now,
            fade_room,
            show_cues: if matches!(cue.kind, CueKind::Control(_)) {
                cue_list(&|_| true)
            } else {
                Vec::new()
            },
            variant_sets: if matches!(cue.kind, CueKind::Control(_)) {
                show.variants.clone()
            } else {
                Vec::new()
            },
            slide_rows: idx.and_then(|i| slide_rows(show, i)),
            in_slides: cue
                .parent
                .and_then(|p| show.cue(p))
                .is_some_and(|g| matches!(&g.kind, CueKind::Group(g) if g.slides.is_some())),
            enter: match idx {
                Some(i) if show.is_enter_group(i) => Enter::Group,
                Some(i) if show.entered_group(i).is_some() => Enter::Child,
                _ if matches!(&cue.kind, CueKind::Group(g) if g.mode == GroupMode::Enter) => {
                    Enter::Group
                }
                _ => Enter::No,
            },
            group_next: idx
                .filter(|_| matches!(cue.kind, CueKind::Group(_)))
                .and_then(|_| engine.group_next(show, cue.id))
                .and_then(|id| show.cue(id))
                .map(cue_label),
            template,
        }
    }

    /// The outputs a media cue's form offers.
    fn choices(&self, live_sound: bool) -> OutputChoices<'_> {
        OutputChoices {
            video: &self.outputs,
            mapped: &self.mapped_outputs,
            audio: &self.audio_outputs,
            live_sound,
            buses: &self.show_buses,
            rooms: &self.cue_rooms,
            place_now: self.place_now,
            template: self.template,
            pictures: &self.picture_cues,
        }
    }
}

/// The selected cue's controls on tab `tab` (`inspector::panel` draws the
/// header and the tabs).
fn inspector_one(
    ui: &mut Ui,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
    tab: Part,
) {
    let Some(idx) = st.selected.and_then(|id| show.cue_index(id)) else {
        ui.label(RichText::new("Select a cue to edit it.").weak());
        return;
    };
    let cx = {
        let show: &Show = show;
        FormCx::of(ui, show, engine, st, &show.cues[idx], Some(idx))
    };
    let timeline = if tab == Part::Basics {
        timeline_rows(show, idx, engine)
    } else {
        None
    };
    let selected_id = show.cues[idx].id;
    cue_form(ui, &mut show.cues[idx], &cx, engine, st, actions, tab);
    // A control cue's timeline action is part of what it does; a clip's
    // run-out and lead-in are about its time.
    let rows_here = match &show.cues[idx].kind {
        CueKind::Control(_) => tab == Part::Basics,
        k if k.media().is_some() => tab == Part::Time,
        _ => false,
    };
    if rows_here {
        timeline::inspector_rows(ui, show, idx);
    }
    // What it plays for each choice of the variant set it follows.
    if tab == Part::Basics {
        variants_ui::cue_section(ui, show, idx, &st.missing, actions);
    }
    if let Some(rows) = &timeline {
        let at = match engine.status(selected_id) {
            CueStatus::Playing { elapsed, .. } => Some(elapsed),
            _ => None,
        };
        timeline_panel(ui, rows, at, actions);
    }
}

/// The rows of a cue that are the cue itself: its number, name, whether it
/// is armed, its colour and notes (Basics).
fn identity_rows(ui: &mut Ui, cue: &mut Cue, template: bool) {
    egui::Grid::new("basics")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            if !template {
                ui.label("Number");
                ui.add(egui::TextEdit::singleline(&mut cue.number).desired_width(80.0));
                ui.end_row();
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut cue.name).desired_width(260.0));
                ui.end_row();
            }
            ui.label("Armed");
            // The flag shares the row (a flag is one cue's note, never a
            // template's), so the rows below stay where they were.
            ui.horizontal(|ui| {
                ui.checkbox(&mut cue.armed, "").on_hover_text(
                    "A disarmed cue is skipped as if it weren't in the list: GO passes over \
                     it, continues don't fire it, and its group doesn't start it.",
                );
                if !template {
                    ui.add_space(16.0);
                    let r = ui.checkbox(&mut cue.flagged, "Flagged");
                    #[cfg(test)]
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("inspector_flagged"), r.rect));
                    r.on_hover_text(
                        "Marked to come back to: shown in the list, found by Find's \
                         \"flagged\", Ctrl+G steps to the next one. Saved in the show.",
                    );
                }
            });
            ui.end_row();
            ui.label("Colour");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for color in CueColor::ALL {
                    let [r, g, b] = color.rgb();
                    let on = cue.color == Some(color);
                    let swatch = egui::Button::new("")
                        .fill(Color32::from_rgb(r, g, b))
                        .stroke(Stroke::new(if on { 2.0 } else { 0.0 }, Color32::WHITE))
                        .min_size(Vec2::new(18.0, 18.0));
                    if ui.add(swatch).on_hover_text(color.label()).clicked() {
                        cue.color = if on { None } else { Some(color) };
                    }
                }
            });
            ui.end_row();
            ui.label("Notes");
            ui.add(
                egui::TextEdit::multiline(&mut cue.notes)
                    .desired_rows(3)
                    .desired_width(260.0),
            );
            ui.end_row();
        });
}

/// What fires a cue, and what it does after (Triggers).
fn trigger_rows(
    ui: &mut Ui,
    cue: &mut Cue,
    st: &UiState,
    actions: &mut Vec<Action>,
    template: bool,
    enter: Enter,
) {
    egui::Grid::new("triggers")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Pre-wait");
            secs(ui, &mut cue.pre_wait);
            ui.end_row();
            ui.label("Continue");
            if cue.parent.is_some() && enter != Enter::Child {
                ui.label(RichText::new("Decided by the group").weak());
            } else {
                // A "start first and enter" group's own continue isn't
                // followed (its children's are): greyed, kept as it is.
                ui.add_enabled_ui(enter != Enter::Group, |ui| {
                    egui::ComboBox::from_id_salt("continue")
                        .selected_text(cue.continue_mode.label())
                        .show_ui(ui, |ui| {
                            for m in ContinueMode::ALL {
                                ui.selectable_value(&mut cue.continue_mode, m, m.label());
                            }
                        });
                });
                if enter == Enter::Group {
                    ui.end_row();
                    ui.label("");
                    ui.label(RichText::new(ENTER_CONTINUE_WORDS).weak());
                }
            }
            ui.end_row();
            ui.label("On cart");
            ui.checkbox(&mut cue.cart, "").on_hover_text(format!(
                "Show this cue as a button on the cart ({}).",
                settings::CART_ITEM.path()
            ));
            ui.end_row();
            // (A key, a note or a time fires one cue: a template has none.)
            if template {
                return;
            }
            ui.label("Hotkey");
            ui.horizontal(|ui| {
                if st.capture_hotkey == Some(cue.id) {
                    ui.label(RichText::new("Press a key…").color(PLAYHEAD));
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CaptureHotkey(None));
                    }
                } else {
                    let text = cue.hotkey.clone().unwrap_or_else(|| "none".into());
                    if ui
                        .button(text)
                        .on_hover_text(
                            "Click, then press a letter, digit or F-key. Pressing it \
                             later fires this cue without moving the playhead.",
                        )
                        .clicked()
                    {
                        actions.push(Action::CaptureHotkey(Some(cue.id)));
                    }
                    if cue.hotkey.is_some() && ui.small_button("Clear").clicked() {
                        actions.push(Action::SetHotkey(cue.id, None));
                    }
                }
            });
            ui.end_row();
            ui.label("MIDI note");
            ui.horizontal(|ui| {
                let mut on = cue.midi_note.is_some();
                let mut note = cue.midi_note.unwrap_or(60);
                let on_changed = ui
                    .checkbox(&mut on, "")
                    .on_hover_text(
                        "A MIDI note-on with this number fires this cue (needs MIDI \
                         control on). Otherwise the note number is looked up as a cue number.",
                    )
                    .changed();
                let note_changed = ui
                    .add_enabled(on, egui::DragValue::new(&mut note).range(0..=127))
                    .changed();
                if on_changed || note_changed {
                    actions.push(Action::SetMidiNote(cue.id, on.then_some(note)));
                }
            });
            ui.end_row();
            ui.label("Timecode");
            ui.horizontal(|ui| {
                let mut on = cue.timecode.is_some();
                let mut t = cue.timecode.unwrap_or_default();
                ui.checkbox(&mut on, "").on_hover_text(
                    "Fire this cue when incoming MIDI Time Code reaches this time \
                     (turn on “Follow MIDI Time Code” under Remote control).",
                );
                ui.add_enabled_ui(on, |ui| {
                    let part = |ui: &mut Ui, v: &mut u8, max: u8, sep: bool| {
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0..=max)
                                .custom_formatter(|n, _| format!("{:02}", n as u8)),
                        );
                        if sep {
                            ui.label(":");
                        }
                    };
                    ui.spacing_mut().item_spacing.x = 2.0;
                    part(ui, &mut t.hours, 23, true);
                    part(ui, &mut t.minutes, 59, true);
                    part(ui, &mut t.seconds, 59, true);
                    part(ui, &mut t.frames, 29, false);
                });
                cue.timecode = on.then_some(t);
            });
            ui.end_row();
            ui.label("Clock");
            ui.horizontal(|ui| {
                let mut on = cue.clock.is_some();
                let (mut h, mut m, mut s) = cue.clock.map_or((18, 0, 0), TimeOfDay::hms);
                ui.checkbox(&mut on, "").on_hover_text(
                    "Fire this cue when the time of day reaches this time, to the second. \
                     It only fires for time that passes while NewQ is running.",
                );
                ui.add_enabled_ui(on, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (v, max, sep) in
                        [(&mut h, 23, true), (&mut m, 59, true), (&mut s, 59, false)]
                    {
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0..=max)
                                .custom_formatter(|n, _| format!("{:02}", n as u32)),
                        );
                        if sep {
                            ui.label(":");
                        }
                    }
                });
                cue.clock = on.then(|| TimeOfDay::new(h, m, s).unwrap_or_default());
            });
            ui.end_row();
        });
}

/// A cue's controls on tab `tab`: the selected cue's, or a template's
/// (`cx.template`). Basics shows the cue itself beside what its kind does
/// (side by side when there is room).
fn cue_form(
    ui: &mut Ui,
    cue: &mut Cue,
    cx: &FormCx,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
    tab: Part,
) {
    match tab {
        Part::Basics if ui.available_width() >= inspector::SIDE_BY_SIDE => {
            ui.columns(2, |cols| {
                identity_rows(&mut cols[0], cue, cx.template);
                kind_form(&mut cols[1], cue, cx, engine, st, actions, tab);
            });
        }
        Part::Basics => {
            identity_rows(ui, cue, cx.template);
            ui.separator();
            kind_form(ui, cue, cx, engine, st, actions, tab);
        }
        Part::Triggers => trigger_rows(ui, cue, st, actions, cx.template, cx.enter),
        _ => kind_form(ui, cue, cx, engine, st, actions, tab),
    }
}

/// What a cue's kind shows on tab `tab`.
fn kind_form(
    ui: &mut Ui,
    cue: &mut Cue,
    cx: &FormCx,
    engine: &mut Engine,
    st: &mut UiState,
    actions: &mut Vec<Action>,
    tab: Part,
) {
    let basics = tab == Part::Basics;
    let cue_type = cue.kind.cue_type();
    let cue_id = cue.id;
    let cue_name = cue.name.clone();
    let mut new_name: Option<String> = None;
    if cx.in_slides && matches!(tab, Part::Basics | Part::Time) {
        ui.label(
            RichText::new(
                "A slide: its start, fade and hold are set by the slide show (select the \
                 slide show to change them). The rest is as for any image.",
            )
            .weak(),
        );
    }
    // A kind's own part (on Basics), then its playback settings for the tab.
    let media = |ui: &mut Ui, m: &mut MediaCue, engine: &mut Engine, actions: &mut Vec<Action>| {
        media_inspector(
            ui,
            cue_id,
            cue_type,
            m,
            cx.choices(false),
            engine,
            actions,
            tab,
        )
    };
    match &mut cue.kind {
        CueKind::Video(m) | CueKind::Image(m) | CueKind::Audio(m) => {
            // An image sequence's pattern, frames, rate and gaps.
            if cue_type == CueType::Video && basics && !cx.template {
                sequence_ui::inspector(ui, m, &mut st.seq_scans);
            }
            media(ui, m, engine, actions)
        }
        CueKind::Fade(f) => fade_form(ui, f, cue_id, cx, tab),
        CueKind::Control(c) if basics => {
            let candidates: Vec<(CueId, String)> = cx
                .show_cues
                .iter()
                .filter(|x| x.0 != cue_id)
                .cloned()
                .collect();
            let before = c.action;
            egui::Grid::new("control")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Do");
                    // Two columns, the cue actions and the timeline ones, so
                    // every action is in sight without scrolling (one column
                    // was taller than egui lets a combo be, and hid the last).
                    let combo = egui::ComboBox::from_id_salt("control_action")
                        .selected_text(c.action.label())
                        .height(ui.ctx().content_rect().height())
                        .show_ui(ui, |ui| {
                            let n = ControlAction::ALL.len() - ControlAction::TIMELINE.len();
                            let (cues, timelines) = ControlAction::ALL.split_at(n);
                            ui.horizontal_top(|ui| {
                                for (i, (head, actions)) in
                                    [("On a cue", cues), ("On a timeline", timelines)]
                                        .into_iter()
                                        .enumerate()
                                {
                                    if i > 0 {
                                        ui.separator();
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(head).weak().small());
                                        for &a in actions {
                                            let _r = ui
                                                .selectable_value(&mut c.action, a, a.label())
                                                .on_hover_text(a.description());
                                            // For the tests: each action's row, and what is seen of the popup.
                                            #[cfg(test)]
                                            ui.data_mut(|d| {
                                                d.get_temp_mut_or_default::<Vec<(
                                                        ControlAction,
                                                        egui::Rect,
                                                        egui::Rect,
                                                    )>>(
                                                        egui::Id::new("control_action_rows")
                                                    )
                                                    .push((a, _r.rect, ui.clip_rect()))
                                            });
                                        }
                                    });
                                }
                            });
                        });
                    #[cfg(test)]
                    ui.data_mut(|d| {
                        d.insert_temp(egui::Id::new("control_action_combo"), combo.response.rect)
                    });
                    let _ = combo;
                    ui.end_row();
                    if c.action == ControlAction::SetVariant {
                        variants_ui::set_variant_rows(ui, c, &cx.variant_sets);
                    }
                    if c.action.needs_target() && !cx.template {
                        #[cfg(test)]
                        timeline::note_row(ui, "cue_picker");
                        ui.label("Cue");
                        cue_picker(ui, "control_target", &candidates, &mut c.target, "(none)");
                        ui.end_row();
                    }
                });
            ui.label(RichText::new(c.description()).weak());
            // A cue still called what its action was follows it.
            if before != c.action && cue_name == before.label() {
                new_name = Some(c.action.label().to_string());
            }
        }
        CueKind::Stop(s) if basics => {
            egui::Grid::new("stop")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    if !cx.template {
                        ui.label("Target");
                        cue_picker(
                            ui,
                            "stop_target",
                            &cx.media_cues,
                            &mut s.target,
                            "Everything",
                        );
                        ui.end_row();
                    }
                    ui.label("Fade out");
                    ui.checkbox(&mut s.use_own_fade, "Use each cue's own fade-out");
                    ui.end_row();
                    ui.label("");
                    ui.add_enabled_ui(!s.use_own_fade, |ui| secs(ui, &mut s.fade));
                    ui.end_row();
                });
        }
        CueKind::Text(t) => {
            if basics {
                text_cue::words(ui, cue_id, t);
            }
            if tab == Part::Style {
                text_cue::style(ui, cue_id, t, cx.template, actions);
            }
            media(ui, &mut t.media, engine, actions);
        }
        CueKind::Shader(s) => {
            if basics && cx.template {
                ui.label(RichText::new(TEMPLATE_OWN_SHADER).weak());
            } else if basics {
                shader_cue::inspector(ui, cue_id, s, &mut st.shader_looks, actions);
            }
            media(ui, &mut s.media, engine, actions);
        }
        CueKind::Shape(s) => {
            if basics {
                shape_inspector(ui, s);
            }
            media(ui, &mut s.media, engine, actions);
        }
        CueKind::Send(s) if basics => send_inspector(ui, s, &st.midi_out_ports),
        CueKind::Timecode(t) if basics => {
            timecode_out_inspector(ui, t, &st.midi_out_ports, &cx.audio_outputs)
        }
        CueKind::Camera(c) => {
            if basics && cx.template {
                ui.label(RichText::new(TEMPLATE_OWN_DEVICE).weak());
            } else if basics {
                camera_inspector(ui, c, engine);
            }
            if tab == Part::Levels && cx.template {
                // (Where its sound comes from is each cue's own, as its device.)
                let mut shown = c.clone();
                camera_sound_inspector(ui, &mut shown, st);
                c.sound = shown.sound;
                c.sound_channel = shown.sound_channel;
                ui.separator();
            } else if tab == Part::Levels {
                camera_sound_inspector(ui, c, st);
                ui.separator();
            }
            let live_sound = c.sound;
            media_inspector(
                ui,
                cue_id,
                cue_type,
                &mut c.media,
                cx.choices(live_sound),
                engine,
                actions,
                tab,
            );
        }
        CueKind::LiveAudio(c) => {
            if basics && cx.template {
                // (The input is each cue's own; its channels are the template's.)
                let mut shown = c.clone();
                live_audio_inspector(ui, &mut shown, st);
                c.input_channel = shown.input_channel;
                ui.label(RichText::new(TEMPLATE_OWN_DEVICE).weak());
            } else if basics {
                live_audio_inspector(ui, c, st);
            }
            media(ui, &mut c.media, engine, actions);
        }
        CueKind::Group(g) if basics => {
            egui::Grid::new("group")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Mode");
                    egui::ComboBox::from_id_salt("group_mode")
                        .selected_text(g.mode.label())
                        .show_ui(ui, |ui| {
                            // A slide show is timed all together or in order.
                            let modes: &[GroupMode] = if g.slides.is_some() {
                                &GroupMode::ALL[..2]
                            } else {
                                &GroupMode::ALL
                            };
                            for &m in modes {
                                ui.selectable_value(&mut g.mode, m, m.label())
                                    .on_hover_text(m.description());
                            }
                        });
                    ui.end_row();
                    if g.mode == GroupMode::Playlist && g.slides.is_none() {
                        ui.label("");
                        ui.checkbox(&mut g.looping, "Loop")
                            .on_hover_text(GROUP_LOOP_WORDS);
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut g.shuffle, "Shuffle")
                            .on_hover_text(GROUP_SHUFFLE_WORDS);
                        ui.end_row();
                    }
                    if g.mode == GroupMode::Random {
                        ui.label("");
                        ui.checkbox(&mut g.no_repeat, "Don't repeat until all have played")
                            .on_hover_text(GROUP_NO_REPEAT_WORDS);
                        ui.end_row();
                    }
                    // Which child comes next, when it is known (the draws are
                    // made ahead: `engine::draws`).
                    if !cx.template
                        && (g.draws() || g.loops())
                        && let Some(next) = cx.group_next.as_ref()
                    {
                        ui.label("Next");
                        ui.label(next);
                        ui.end_row();
                    }
                });
            ui.label(RichText::new(g.mode.description()).weak());
            if g.loops() {
                ui.label(RichText::new(GROUP_LOOP_WORDS).weak());
            }
            ui.label(
                RichText::new(
                    "Adding a cue while the group is selected puts it inside. Children's \
                     pre-waits are measured within the group.",
                )
                .weak(),
            );
            if let (Some(d), Some(rows)) = (&mut g.slides, &cx.slide_rows) {
                slides_panel(ui, cue_id, d, rows, actions);
            }
            if g.mode == GroupMode::Timeline && g.slides.is_none() && !cx.template {
                ui.separator();
                let was = g.timeline.clone().unwrap_or_default();
                let mut s = was.clone();
                // Frames typed in a start are at the rate coming in.
                let fps = engine
                    .incoming
                    .last()
                    .map_or(crate::timecode::Rate::default(), |(c, _)| c.rate)
                    .nominal();
                timeline::settings_fields(ui, &mut s, fps);
                if s != was {
                    // Back to none at the defaults, so the group is written as before.
                    g.timeline = (!s.is_default()).then_some(s);
                }
                let key = crate::timeline::TimelineKey::Group(cue_id);
                if cx.open_on == Some(key) {
                    // The editor is on this group already, beside the inspector.
                    ui.label(RichText::new("Its tracks are open in the timeline editor.").weak());
                    #[cfg(test)]
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("open_in_editor"), false));
                } else {
                    let hover = if cx.ws_chosen {
                        "Its tracks, in the timeline workspace"
                    } else {
                        "Its tracks, under the cue list"
                    };
                    ui.horizontal(|ui| {
                        let b = ui.button("Open in timeline editor").on_hover_text(hover);
                        #[cfg(test)]
                        ui.data_mut(|d| {
                            d.insert_temp(egui::Id::new("open_in_editor_button"), b.rect)
                        });
                        if b.clicked() {
                            // (A Timeline pane behind another tab comes to the front.)
                            actions
                                .push(Action::Timeline(timeline::TimelineAction::Open(Some(key))));
                        }
                    });
                    #[cfg(test)]
                    ui.data_mut(|d| d.insert_temp(egui::Id::new("open_in_editor"), true));
                }
            }
        }
        CueKind::Wait(w) if basics => {
            egui::Grid::new("wait")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Duration");
                    secs(ui, &mut w.duration);
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "Set Continue to Auto-follow to fire the next cue when the wait ends.",
                )
                .weak(),
            );
        }
        CueKind::Screen(_) if basics && cx.template => {
            ui.label(RichText::new(TEMPLATE_OWN_SCREEN).weak());
        }
        CueKind::Screen(s) if basics => {
            screen_cue::inspector(ui, cue_id, s, &cx.screen_choices, actions)
        }
        CueKind::Unknown(_) if basics => {
            let note = cue.kind.unknown_note().unwrap_or_default();
            ui.label(RichText::new(format!("❓ {note}.")).strong());
            ui.label(
                RichText::new(
                    "This NewQ keeps it as it was and saves it so, for the newer NewQ to \
                     play; here firing it does nothing, and GO on it only moves to the next cue.",
                )
                .weak(),
            );
        }
        // (The kinds above have nothing on the other tabs.)
        _ => {}
    }
    if let Some(n) = new_name {
        cue.name = n;
    }
}

/// What a shader cue's template says on Basics: its file and numbers are its own.
const TEMPLATE_OWN_SHADER: &str = "A shader cue's file and its numbers are each cue's own: \
     its template gives the rest (display, layer, fades, geometry, effects, triggers).";

/// What a camera's or a sound input's template says: the device is each cue's.
const TEMPLATE_OWN_DEVICE: &str = "The device (and a camera's mode) is each cue's own: \
     a new cue keeps the one it is made with.";

/// What a screen cue's template says on Basics.
const TEMPLATE_OWN_SCREEN: &str = "The screen a cue moves and where to are each cue's own: \
     its template gives its triggers.";

/// A fade cue's controls on tab `tab`: what it fades and how long on Basics,
/// the levels on Levels, the picture's on Geometry, a shader's numbers on Effects.
fn fade_form(ui: &mut Ui, f: &mut FadeCue, cue_id: CueId, cx: &FormCx, tab: Part) {
    let fade_buses: Vec<(BusId, String)> =
        cx.show_buses.iter().map(|b| (b.0, b.1.clone())).collect();
    let candidates: Vec<_> = cx
        .media_cues
        .iter()
        .filter(|c| c.0 != cue_id)
        .cloned()
        .collect();
    let on_bus = f.bus.is_some();
    let grid = |id: &str| egui::Grid::new(id).num_columns(2).spacing([12.0, 6.0]);
    match tab {
        Part::Basics => {
            grid("fade").show(ui, |ui| {
                if !fade_buses.is_empty() || f.bus.is_some() {
                    ui.label("Fades");
                    ui.horizontal(|ui| {
                        let r = ui.selectable_label(f.bus.is_none(), "A cue");
                        audio_buses::note_control(ui, "Fade ▸ A cue", &r);
                        if r.clicked() {
                            f.bus = None;
                        }
                        let r = ui.selectable_label(f.bus.is_some(), "A bus");
                        audio_buses::note_control(ui, "Fade ▸ A bus", &r);
                        if r.clicked() && f.bus.is_none() {
                            f.bus = fade_buses.first().map(|b| b.0);
                            // (An older NewQ, which doesn't know buses,
                            // then fades nothing rather than a cue.)
                            f.target = None;
                            f.opacity = None;
                            f.stop_target = false;
                            f.volume_db.get_or_insert(-10.0);
                        }
                    });
                    ui.end_row();
                }
                if let Some(bus) = &mut f.bus {
                    ui.label("Bus");
                    let mut chosen = Some(*bus);
                    audio_buses::cue_bus_combo(ui, &fade_buses, &mut chosen);
                    if let Some(c) = chosen {
                        *bus = c;
                    }
                    ui.end_row();
                } else if !cx.template {
                    ui.label("Target");
                    cue_picker(ui, "fade_target", &candidates, &mut f.target, "(none)");
                    ui.end_row();
                }
                ui.label("Duration");
                secs(ui, &mut f.duration);
                ui.end_row();
                ui.label("Curve");
                curve_combo(ui, "fade_curve", &mut f.curve);
                ui.end_row();
                if f.bus.is_some() {
                    return;
                }
                ui.label("");
                ui.checkbox(&mut f.stop_target, "Stop target when done");
                ui.end_row();
                ui.label("Presets");
                ui.horizontal(|ui| {
                    if ui.button("Fade out & stop").clicked() {
                        f.opacity = Some(0.0);
                        f.volume_db = Some(MIN_DB);
                        f.stop_target = true;
                    }
                    if ui.button("Fade to full").clicked() {
                        f.opacity = Some(1.0);
                        f.volume_db = Some(0.0);
                        f.stop_target = false;
                    }
                    if ui.button("Dim to 50%").clicked() {
                        f.opacity = Some(0.5);
                        f.volume_db = Some(-6.0);
                        f.stop_target = false;
                    }
                });
                ui.end_row();
            });
        }
        Part::Levels if on_bus => {
            grid("fade_levels").show(ui, |ui| {
                ui.label("Level");
                let mut vol = f.volume_db.unwrap_or(0.0);
                let r = db_slider(ui, &mut vol);
                audio_buses::note_control(ui, "Fade ▸ Bus level", &r);
                f.volume_db = Some(vol);
                ui.end_row();
                ui.label("");
                ui.label(
                    RichText::new(
                        "The bus keeps the level it is faded to until another fade moves it.",
                    )
                    .weak()
                    .small(),
                );
                ui.end_row();
            });
        }
        Part::Levels => {
            grid("fade_levels").show(ui, |ui| {
                let mut set_vol = f.volume_db.is_some();
                ui.checkbox(&mut set_vol, "Volume");
                let mut vol = f.volume_db.unwrap_or(MIN_DB);
                ui.add_enabled_ui(set_vol, |ui| db_slider(ui, &mut vol));
                f.volume_db = set_vol.then_some(vol);
                ui.end_row();
                ui.label("Crosspoints")
                    .on_hover_text("Fade crosspoints the target's matrix already has");
                ui.vertical(|ui| {
                    let mut remove = None;
                    for (i, c) in f.matrix.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label("in");
                            let mut from = u32::from(c.from) + 1;
                            ui.add(egui::DragValue::new(&mut from).range(1..=64));
                            c.from = (from - 1) as u8;
                            ui.label("out");
                            let mut to = u32::from(c.to) + 1;
                            ui.add(egui::DragValue::new(&mut to).range(1..=256));
                            c.to = (to - 1) as u16;
                            ui.add(
                                egui::DragValue::new(&mut c.db)
                                    .range(MIN_DB..=12.0)
                                    .suffix(" dB"),
                            );
                            if ui.small_button("x").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        f.matrix.remove(i);
                    }
                    if ui.small_button("+ crosspoint").clicked() {
                        f.matrix.push(crate::show::Crosspoint {
                            from: 0,
                            to: 0,
                            db: 0.0,
                        });
                    }
                });
                ui.end_row();
                if let Some((speakers, from)) = &cx.fade_room {
                    ui.label("Place");
                    ui.vertical(|ui| room_audio::fade_place(ui, &mut f.place, speakers, *from));
                    ui.end_row();
                }
            });
        }
        Part::Geometry | Part::Effects if on_bus => {
            ui.label(RichText::new("A fade of a bus changes only its level.").weak());
        }
        Part::Geometry => {
            grid("fade_geometry").show(ui, |ui| {
                let mut set_op = f.opacity.is_some();
                ui.checkbox(&mut set_op, "Opacity");
                let mut op = f.opacity.unwrap_or(0.0);
                ui.add_enabled(set_op, egui::Slider::new(&mut op, 0.0..=1.0));
                f.opacity = set_op.then_some(op);
                ui.end_row();
                for (label, field, range, speed) in [
                    ("Position X", &mut f.geometry.x, -2.0..=2.0, 0.005),
                    ("Position Y", &mut f.geometry.y, -2.0..=2.0, 0.005),
                    ("Scale X", &mut f.geometry.scale_x, 0.0..=4.0, 0.01),
                    ("Scale Y", &mut f.geometry.scale_y, 0.0..=4.0, 0.01),
                    ("Rotation", &mut f.geometry.rotation, -360.0..=360.0, 0.5),
                ] {
                    let mut set = field.is_some();
                    ui.checkbox(&mut set, label)
                        .on_hover_text("Move the target's picture here over the duration");
                    let mut v = field.unwrap_or(match label {
                        "Scale X" | "Scale Y" => 1.0,
                        _ => 0.0,
                    });
                    ui.add_enabled(set, egui::DragValue::new(&mut v).range(range).speed(speed));
                    *field = set.then_some(v);
                    ui.end_row();
                }
            });
        }
        Part::Effects => match &cx.fade_shader {
            Some((decls, values)) => shader_cue::fade_targets(ui, decls, values, &mut f.shader),
            None => {
                ui.label(
                    RichText::new(
                        "Aimed at a shader cue, a fade moves its numbers: they are set here.",
                    )
                    .weak(),
                );
            }
        },
        Part::Style | Part::Triggers | Part::Time => {}
    }
}

fn curve_combo(ui: &mut Ui, id: &str, curve: &mut Curve) {
    audio_buses::fade_curve_combo(ui, id, curve);
}

/// The outputs a cue can be sent to, by id and name.
struct OutputChoices<'a> {
    video: &'a [(OutputId, String)],
    /// Mapped projectors' displays: listed last, greyed (they take no cues).
    mapped: &'a [(OutputId, String)],
    audio: &'a [(AudioOutputId, String)],
    /// A camera that plays its sound: its level and audio output are shown.
    live_sound: bool,
    /// The show's buses: id, name and how many channels.
    buses: &'a [(BusId, String, usize)],
    /// The buses placed in the room, with their speakers.
    rooms: &'a [(BusId, Vec<crate::show::Speaker>)],
    /// Where the cue's sound is in the room now, while it plays.
    place_now: Option<crate::show::Place>,
    /// A template's: no file to choose.
    template: bool,
    /// The other cues with a picture (a track matte's choices).
    pictures: &'a [(CueId, String)],
}

/// What the Deinterlace choice does, said where it is chosen.
pub const DEINTERLACE_WORDS: &str = "An interlaced picture (1080i, 576i from a broadcast camera \
     or a tape) is two half-pictures woven together, and shows combed edges on anything that \
     moves. Automatic makes it whole when the file says it is interlaced or a Blackmagic \
     card is asked for an interlaced mode; a progressive picture is left exactly as it was. \
     For an NDI source Automatic is Off (NDI's own flag can't be trusted): set On for an \
     interlaced one. On always does, Off never. One picture a frame, at the frame rate. \
     (Not for Hap files, which go to the graphics card as they are.)";

#[allow(clippy::too_many_arguments)]
fn media_inspector(
    ui: &mut Ui,
    cue_id: CueId,
    ty: CueType,
    m: &mut MediaCue,
    choices: OutputChoices,
    engine: &mut Engine,
    actions: &mut Vec<Action>,
    tab: Part,
) {
    let OutputChoices {
        video: outputs,
        mapped: mapped_outputs,
        audio: audio_outputs,
        live_sound,
        buses: show_buses,
        rooms,
        place_now,
        template,
        pictures,
    } = choices;
    // Which tab's rows are drawn (`inspector`'s tabs).
    let (basics, time, levels, geometry, effects) = (
        tab == Part::Basics,
        tab == Part::Time,
        tab == Part::Levels,
        tab == Part::Geometry,
        tab == Part::Effects,
    );
    // On a bus placed in the room: summed to one point, panned by its place.
    let in_room = m.audio_bus.is_some_and(|b| rooms.iter().any(|r| r.0 == b));
    let bus_names: Vec<(BusId, String)> = show_buses.iter().map(|b| (b.0, b.1.clone())).collect();
    // Channels of the cue's bus, when it sends to one.
    let bus_width = m
        .audio_bus
        .and_then(|id| show_buses.iter().find(|b| b.0 == id))
        .map(|b| b.2);
    let visual = !matches!(ty, CueType::Audio | CueType::LiveAudio);
    // Text, images and live sound are held or run for a time rather than
    // played from a file.
    let timed = matches!(
        ty,
        CueType::Image
            | CueType::Text
            | CueType::Shape
            | CueType::Shader
            | CueType::Camera
            | CueType::LiveAudio
    );
    // What is shown has no sound (a camera unless it plays its own); the rest
    // is played (with volume and output).
    let still = matches!(
        ty,
        CueType::Image | CueType::Text | CueType::Shape | CueType::Shader
    ) || (ty == CueType::Camera && !live_sound);
    // Text, cameras and live sound have no file to choose (a shader's is
    // chosen on its own part of the page: it is no media file).
    let is_text = matches!(
        ty,
        CueType::Text | CueType::Shape | CueType::Shader | CueType::Camera | CueType::LiveAudio
    );
    egui::Grid::new("media")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            if !is_text && basics && !template {
                ui.label("File");
            ui.horizontal(|ui| {
                let name = m
                    .file
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "(none)".into());
                ui.label(RichText::new(name).strong())
                    .on_hover_text(m.file.display().to_string());
                if ui.button("Browse…").clicked() {
                    actions.push(Action::AskFile(DialogFor::BrowseFile(cue_id, ty)));
                }
                // A video that isn't Hap can be made into a Hap copy, which plays with
                // far less work for the computer (`hap_offer`).
                let offer = if ty == CueType::Video
                    && !m.file.as_os_str().is_empty()
                    && m.sequence.is_none()
                {
                    match engine.probe_state(&m.file) {
                        ProbeState::Ready(i) => hap_offer(i),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(note) = offer {
                    ui.menu_button("Convert to Hap", |ui| {
                        for k in HapKind::ALL {
                            if ui.button(k.label()).clicked() {
                                actions.push(Action::ConvertToHap(cue_id, k));
                                ui.close();
                            }
                        }
                        ui.label(
                            RichText::new(
                                "Makes a copy beside the original and plays that. Hap files \
                                 are large; the card does the rest of the work.",
                            )
                            .weak()
                            .small(),
                        );
                        if let Some(note) = &note {
                            ui.label(RichText::new(note).weak().small());
                        }
                    });
                }
            });
            ui.end_row();
            ui.label("");
            let info = if m.file.as_os_str().is_empty() {
                RichText::new("Choose a file").weak()
            } else {
                match engine.media_probe(m) {
                    ProbeState::Pending => RichText::new("Reading file…").weak(),
                    ProbeState::Failed(e) => RichText::new(format!("⚠ {e}")).color(STOP_RED),
                    ProbeState::Ready(i) => {
                        let here = engine.probe.read_here(&m.file);
                        RichText::new(file_info_words(&i, m.sequence.is_some(), here)).weak()
                    }
                }
            };
            ui.label(info);
            ui.end_row();
            }

            if basics && matches!(ty, CueType::Video | CueType::Camera) {
                ui.label("Deinterlace");
                egui::ComboBox::from_id_salt("deinterlace")
                    .selected_text(m.deinterlace.label())
                    .show_ui(ui, |ui| {
                        for d in crate::show::Deinterlace::ALL {
                            ui.selectable_value(&mut m.deinterlace, d, d.label());
                        }
                    })
                    .response
                    .on_hover_text(DEINTERLACE_WORDS);
                ui.end_row();
            }
            // Its home display is never one of the others.
            if visual && m.also_on.iter().any(|o| Some(*o) == m.output) {
                m.also_on.retain(|o| Some(*o) != m.output);
            }
            if visual && geometry {
                ui.label("Display");
                let sel = m
                    .output
                    .and_then(|o| outputs.iter().chain(mapped_outputs).find(|x| x.0 == o))
                    .map(|x| x.1.clone())
                    .unwrap_or_else(|| "(none)".into());
                egui::ComboBox::from_id_salt("output")
                    .selected_text(sel)
                    .show_ui(ui, |ui| {
                        for (id, name) in outputs {
                            ui.selectable_value(&mut m.output, Some(*id), name);
                        }
                        if !mapped_outputs.is_empty() {
                            ui.separator();
                        }
                        // Shown, never chosen here: a cue on one isn't seen.
                        for (id, name) in mapped_outputs {
                            ui.add_enabled(
                                false,
                                egui::Button::selectable(m.output == Some(*id), name),
                            )
                            .on_disabled_hover_text(MAPPED_TAKES_NO_CUES);
                        }
                    });
                ui.end_row();
                if m.output.is_some_and(|o| mapped_outputs.iter().any(|x| x.0 == o)) {
                    ui.label("");
                    settings::warning(ui, MAPPED_TAKES_NO_CUES);
                    ui.end_row();
                }
                if outputs.len() > 1 {
                    ui.label("Also on");
                    ui.horizontal_wrapped(|ui| {
                        #[cfg(test)]
                        timeline::note_row(ui, "also_on");
                        for (id, name) in outputs.iter().filter(|o| Some(o.0) != m.output) {
                            let mut on = m.also_on.contains(id);
                            let r = ui.checkbox(&mut on, name).on_hover_text(
                                "Show this cue on that display too: the same picture, with the \
                                 same effects, geometry and keyframes, on the same layer",
                            );
                            #[cfg(test)]
                            ui.data_mut(|d| {
                                d.get_temp_mut_or_default::<Vec<(OutputId, egui::Rect)>>(
                                    egui::Id::new("also_on_boxes"),
                                )
                                .push((*id, r.rect))
                            });
                            if r.changed() {
                                if on {
                                    m.also_on.push(*id);
                                } else {
                                    m.also_on.retain(|o| o != id);
                                }
                            }
                        }
                    });
                    ui.end_row();
                }
                ui.label("Layer");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut m.layer).range(-1000..=1000))
                        .on_hover_text(
                            "Which layer of the display this cue is on. A higher layer is drawn \
                             on top of a lower one (1 over 0, 2 over 1 and 0), and layers can go \
                             below 0. A cue replaces (cut, crossfade) only what is on its own \
                             layer; cues on other layers keep playing.",
                        );
                    ui.label(RichText::new("higher is on top").weak());
                });
                ui.end_row();
                if !is_text {
                    ui.label("Fit");
                    egui::ComboBox::from_id_salt("fit")
                        .selected_text(m.fit.label())
                        .show_ui(ui, |ui| {
                            for f in Fit::ALL {
                                ui.selectable_value(&mut m.fit, f, f.label());
                            }
                        });
                    ui.end_row();
                }
                ui.label("Opacity");
                ui.add(egui::Slider::new(&mut m.opacity, 0.0..=1.0));
                ui.end_row();
            }
            if !still && levels {
                ui.label("Volume");
                db_slider(ui, &mut m.volume_db);
                ui.end_row();
                ui.label("Audio output");
                let chosen = m
                    .audio_output
                    .and_then(|id| audio_outputs.iter().find(|o| o.0 == id))
                    .map_or_else(|| "Default".to_string(), |o| o.1.clone());
                egui::ComboBox::from_id_salt("audio_output")
                    .selected_text(chosen)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut m.audio_output, None, "Default");
                        for (id, name) in audio_outputs {
                            ui.selectable_value(&mut m.audio_output, Some(*id), name);
                        }
                    });
                ui.end_row();
                if !bus_names.is_empty() || m.audio_bus.is_some() {
                    ui.label("Bus").on_hover_text(format!(
                        "Send the sound to a bus ({}) in place of straight to the audio \
                         output: its channels are then the bus's",
                        settings::BUSES.path()
                    ));
                    audio_buses::cue_bus_combo(ui, &bus_names, &mut m.audio_bus);
                    ui.end_row();
                }
                // On a bus placed in the room: where its sound is.
                if let Some((_, speakers)) = m
                    .audio_bus
                    .and_then(|b| rooms.iter().find(|r| r.0 == b))
                {
                    ui.label("Place").on_hover_text(
                        "Where its sound is in the room: it is panned over the bus's speakers \
                         by where they are. A fade cue can move it.",
                    );
                    room_audio::place_editor(ui, &mut m.place, speakers, place_now);
                    ui.end_row();
                    ui.label("");
                    ui.label(
                        RichText::new(
                            "Its channels are summed to one point (equal power), so it has no \
                             channels or matrix of its own here.",
                        )
                        .weak()
                        .small(),
                    );
                    ui.end_row();
                }
                // (On a bus placed in the room it has no channels of its own.)
                if !in_room {
                    ui.label("Channels");
                    ui.horizontal(|ui| {
                        let mut first = m.audio_channel + 1;
                        ui.add(egui::DragValue::new(&mut first).range(1..=64))
                            .on_hover_text(
                                "The first device channel; left plays here and right on the next",
                            );
                        m.audio_channel = first.saturating_sub(1);
                        let device = engine.audio.device_status(m.audio_output);
                        let hint = match (bus_width, device) {
                            (Some(w), _) => {
                                let end = usize::from(m.audio_channel) + 2;
                                if end > w {
                                    RichText::new(format!("⚠ the bus has {w} channels"))
                                        .color(PREWAIT)
                                } else {
                                    RichText::new(format!("to {end} (of the bus's {w})")).weak()
                                }
                            }
                            (None, Some(d)) if d.error.is_none() => {
                                let end = usize::from(m.audio_channel) + 2;
                                if end > usize::from(d.channels) {
                                    RichText::new(format!("⚠ device has {} channels", d.channels))
                                        .color(PREWAIT)
                                } else {
                                    RichText::new(format!("to {} (of {})", end, d.channels)).weak()
                                }
                            }
                            (None, Some(_)) => {
                                RichText::new("⚠ device unavailable").color(STOP_RED)
                            }
                            (None, None) => RichText::new("").weak(),
                        };
                        ui.label(hint);
                        let mut on = !m.matrix.is_empty();
                        if ui
                            .checkbox(&mut on, "Matrix")
                            .on_hover_text("Send each channel of the file where you like, at its own level")
                            .changed()
                        {
                            m.matrix = if on {
                                let have = engine_channels(engine, &m.file).min(2);
                                (0..have)
                                    .map(|i| crate::show::Crosspoint {
                                        from: i as u8,
                                        to: m.audio_channel + i as u16,
                                        db: 0.0,
                                    })
                                    .collect()
                            } else {
                                Vec::new()
                            };
                        }
                    });
                    ui.end_row();
                }
            }
            if !time {
                // (The rest of the grid is the time's.)
            } else if visual {
                ui.label("Transition in");
                ui.horizontal_wrapped(|ui| {
                    for t in Transition::ALL {
                        ui.selectable_value(&mut m.transition, t, t.short_label())
                            .on_hover_text(t.description());
                    }
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(m.transition.uses_time(), |ui| {
                        secs(ui, &mut m.fade_in).on_hover_text(
                            "Transition time. Dips spend half going to the colour and half coming up.",
                        );
                    });
                    curve_combo(ui, "media_curve", &mut m.curve);
                });
                ui.end_row();
                if let Some(shape) = m.transition.wipe_shape() {
                    wipe_rows(ui, shape, &mut m.wipe);
                }
                ui.label("");
                ui.label(RichText::new(m.transition.description()).weak().small());
                ui.end_row();
            } else {
                ui.label("Fade in");
                ui.horizontal(|ui| {
                    secs(ui, &mut m.fade_in);
                    curve_combo(ui, "media_curve", &mut m.curve);
                });
                ui.end_row();
            }
            if !time {
                return;
            }
            ui.label("Fade out");
            secs(ui, &mut m.fade_out).on_hover_text(
                "This cue's own fade-out: applied before the media ends, and when the cue is \
                 faded out by hand or by a Stop cue using own fades.",
            );
            ui.end_row();
            if timed {
                ui.label(if matches!(ty, CueType::Camera | CueType::LiveAudio) {
                    "Run for"
                } else {
                    "Hold for"
                });
                let mut d = m.end.unwrap_or(0.0);
                secs(ui, &mut d).on_hover_text("0 = until stopped");
                m.end = (d > 0.0).then_some(d);
                ui.end_row();
            } else {
                ui.label("In / Out");
                ui.horizontal(|ui| {
                    secs(ui, &mut m.start);
                    let mut has_end = m.end.is_some();
                    ui.checkbox(&mut has_end, "");
                    let mut end = m.end.unwrap_or(m.start + 10.0);
                    ui.add_enabled_ui(has_end, |ui| secs(ui, &mut end));
                    m.end = has_end.then_some(end.max(m.start));
                });
                ui.end_row();
                if ty != CueType::Image {
                    ui.label("Waveform");
                    wave_edit::editor(ui, cue_id, ty, m, engine);
                    ui.end_row();
                }
                ui.label("");
                ui.horizontal(|ui| {
                    // With slice markers, Loop is the last slice's.
                    let loop_words = if m.slice_markers.is_empty() {
                        "Loop"
                    } else {
                        "Loop the last slice"
                    };
                    ui.checkbox(&mut m.loop_media, loop_words);
                    if m.loop_media {
                        let mut forever = m.loop_count == 0;
                        ui.checkbox(&mut forever, "Forever");
                        if forever {
                            m.loop_count = 0;
                        } else {
                            m.loop_count = m.loop_count.max(2);
                            ui.add(egui::DragValue::new(&mut m.loop_count).range(1..=9999).suffix(" plays"))
                                .on_hover_text("How many times in all the slice plays");
                        }
                    }
                    if ty == CueType::Video {
                        ui.checkbox(&mut m.hold_last_frame, "Hold last frame");
                    }
                    if ty == CueType::Audio && m.loop_media && m.loop_count == 0 {
                        ui.checkbox(&mut m.play_on, "Devamp plays on").on_hover_text(
                            "Devamp (a control cue, OSC or MSC) ends the loop at the end of \
                             its pass and plays what is in the file after the out point, \
                             instead of stopping there",
                        );
                    }
                });
                ui.end_row();
            }
        });
    if levels
        && !m.matrix.is_empty()
        && !in_room
        && !matches!(
            ty,
            CueType::Image | CueType::Text | CueType::Shape | CueType::Camera
        )
    {
        let device = engine.audio.device_status(m.audio_output);
        let rows = engine_channels(engine, &m.file).clamp(1, audio::MAX_SOURCE_CHANNELS);
        let cols = bus_width
            .unwrap_or_else(|| device.map_or(2, |d| usize::from(d.channels)))
            .clamp(1, 64);
        audio_matrix(ui, m, rows, cols);
    }
    if visual && geometry {
        inspector::section(ui, "Geometry", |ui| {
            geometry_inspector(ui, &mut m.transform)
        });
        motion_inspector(ui, cue_id, m, engine);
    }
    if matches!(ty, CueType::Video | CueType::Audio | CueType::Shader) && time {
        speed_inspector(ui, cue_id, m, engine);
    }
    if effects {
        effects_inspector(ui, cue_id, ty, m, engine);
        if visual {
            inspector::section(ui, "Colour and key", |ui| color_inspector(ui, &mut m.color));
            mask_ui::section(ui, cue_id, m, pictures, template, actions);
        }
    }
    if time && m.loop_media && !timed {
        let what = if !m.slice_markers.is_empty() {
            "The last slice (from the last slice marker to the out point) loops."
        } else if m.end.is_some() {
            "Loops from the in point to the out point."
        } else {
            "Loops from the in point to the end of the file."
        };
        ui.label(RichText::new(what).weak());
    }
}

/// Position, scale, rotation and opacity that change over the cue's time. An
/// animated track replaces the static value above while the cue plays (a fade
/// cue can move it on from there).
fn motion_inspector(ui: &mut Ui, cue_id: CueId, m: &mut MediaCue, engine: &Engine) {
    let length = m.end.filter(|d| *d > 0.0).unwrap_or(10.0);
    let playhead = match engine.status(cue_id) {
        CueStatus::Playing { elapsed, .. } => Some(elapsed),
        _ => None,
    };
    inspector::section(ui, "Animate", |ui| {
        for t in MotionTrack::ALL {
            let spec = t.spec();
            let start = match t {
                MotionTrack::X => m.transform.x,
                MotionTrack::Y => m.transform.y,
                MotionTrack::ScaleX => m.transform.scale_x,
                MotionTrack::ScaleY => m.transform.scale_y,
                MotionTrack::Rotation => m.transform.rotation,
                MotionTrack::Opacity => m.opacity,
            };
            let slot = m.motion.track_mut(t);
            let mut on = slot.is_some();
            if ui.checkbox(&mut on, spec.name).changed() {
                *slot = on.then(|| Animated::new(start));
            }
            if let Some(a) = slot {
                let id = egui::Id::new(("motion_track", cue_id.0, spec.name));
                effect_param(ui, id, a, &spec, length, playhead);
            }
        }
    });
}

/// The effects on a cue: the picture's and the sound's, each with numbers
/// that can be animated (see `show::Effect`).
/// A cue's speed: one number, or keyframes over the cue's time (a ramp up,
/// a slow-down).
fn speed_inspector(ui: &mut Ui, cue_id: CueId, m: &mut MediaCue, engine: &Engine) {
    let length = m.end.filter(|d| *d > 0.0).unwrap_or(10.0);
    let playhead = match engine.status(cue_id) {
        CueStatus::Playing { elapsed, .. } => Some(elapsed),
        _ => None,
    };
    effect_param(
        ui,
        egui::Id::new(("speed", cue_id.0)),
        &mut m.rate,
        &SPEED_SPEC,
        length,
        playhead,
    );
    if m.rate.is_animated() {
        let note = if m.loop_media {
            "The keyframes are in the cue's own time and go on through the passes of the loop, so \
             the loop speeds up and slows down as it goes round. (Devamp plays on doesn't \
             apply while the speed is keyframed.)"
        } else {
            "The keyframes are in the cue's own time: the cue ends when the file does. Sound \
             keeps its pitch (best between half and double speed)."
        };
        ui.label(RichText::new(note).weak().small());
    } else if (m.rate.value - 1.0).abs() > 1e-6 {
        ui.label(RichText::new("Sound keeps its pitch.").weak().small());
    }
}

fn effects_inspector(ui: &mut Ui, cue_id: CueId, ty: CueType, m: &mut MediaCue, engine: &Engine) {
    let picture = !matches!(ty, CueType::Audio | CueType::LiveAudio);
    let sound = matches!(ty, CueType::Video | CueType::Audio | CueType::LiveAudio);
    // How long the lanes are: the cue's own length, or ten seconds.
    let length = m.end.filter(|d| *d > 0.0).unwrap_or(10.0);
    let playhead = match engine.status(cue_id) {
        CueStatus::Playing { elapsed, .. } => Some(elapsed),
        _ => None,
    };
    inspector::section(ui, "Effects", |ui| {
        ui.horizontal(|ui| {
            ui.menu_button("+ Add effect", |ui| {
                let mut add = None;
                for (heading, kinds, allowed) in [
                    ("Picture", &EffectKind::VIDEO, picture),
                    ("Sound", &EffectKind::AUDIO, sound),
                ] {
                    if !allowed {
                        continue;
                    }
                    ui.label(RichText::new(heading).weak().small());
                    for k in kinds {
                        if ui
                            .button(k.label())
                            .on_hover_text(k.description())
                            .clicked()
                        {
                            add = Some(*k);
                        }
                    }
                }
                if let Some(k) = add {
                    m.effects.push(Effect::new(k));
                    ui.close();
                }
            });
            let reads =
                crate::fx::VideoFx::at(&m.effects, playhead.unwrap_or(0.0)).taps_per_pixel();
            if reads > 1 {
                let note = RichText::new(format!("the picture is read {reads}× a pixel")).small();
                ui.label(if reads > 40 {
                    note.color(PREWAIT)
                } else {
                    note.weak()
                })
                .on_hover_text(
                    "A rough measure of what the picture effects ask of the graphics \
                             card: 1 is a plain picture. A wide blur on a big picture is the \
                             costly one; NewQ warns in the status bar if frames run late.",
                );
            }
        });
        if m.effects.is_empty() {
            ui.label(
                RichText::new(
                    "Blur, sharpen, vignette and more for the picture; EQ, filter, \
                         compressor, echo and reverb for the sound. Any number can be used, \
                         and each number can change over the cue with keyframes.",
                )
                .weak()
                .small(),
            );
        }
        let (mut remove, mut up) = (None, None);
        for (i, e) in m.effects.iter_mut().enumerate() {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut e.enabled, "")
                        .on_hover_text("Switch the effect on or off, even while it plays");
                    ui.label(RichText::new(e.kind.label()).strong())
                        .on_hover_text(e.kind.description());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                        if ui
                            .add_enabled(i > 0, egui::Button::new("Up").small())
                            .on_hover_text("Earlier in the chain")
                            .clicked()
                        {
                            up = Some(i);
                        }
                    });
                });
                for (j, spec) in e.kind.params().iter().enumerate() {
                    if e.p.len() <= j {
                        e.p.push(Animated::new(spec.default));
                    }
                    let id = ui.id().with(("fx", cue_id.0, i, j));
                    effect_param(ui, id, &mut e.p[j], spec, length, playhead);
                }
            });
        }
        if let Some(i) = remove {
            m.effects.remove(i);
        } else if let Some(i) = up {
            m.effects.swap(i, i - 1);
        }
        if m.effects.iter().any(|e| e.kind.is_sound()) {
            ui.label(
                RichText::new(
                    "Sound effects are set up when the cue starts: adding or removing one \
                         applies the next time it plays; their numbers and on/off apply at once. \
                         An echo or reverb tail stops when the sound does.",
                )
                .weak()
                .small(),
            );
        }
    });
}

/// One number of an effect: its value, a switch to animate it, and when it is
/// animated its keyframes on a lane (click to add, drag to move, right-click
/// to remove), with the selected one's time, value and easing below.
fn effect_param(
    ui: &mut Ui,
    id: egui::Id,
    a: &mut Animated,
    spec: &ParamSpec,
    length: f64,
    playhead: Option<f64>,
) {
    let range = spec.max - spec.min;
    ui.horizontal(|ui| {
        ui.label(spec.name);
        if !a.is_animated() {
            ui.add(
                egui::DragValue::new(&mut a.value)
                    .range(spec.min..=spec.max)
                    .speed(range / 200.0)
                    .fixed_decimals(spec.decimals)
                    .suffix(spec.unit),
            );
        } else if let Some(t) = playhead {
            ui.label(RichText::new(format!("{:.*}{}", spec.decimals, a.at(t), spec.unit)).weak());
        }
        let mut on = a.is_animated();
        if ui
            .toggle_value(&mut on, "Animate")
            .on_hover_text(if a.is_animated() {
                "Animated with keyframes. Click to go back to one fixed value."
            } else {
                "Animate: make this number change over the cue, with keyframes."
            })
            .changed()
        {
            if on {
                a.keys.clear();
                a.set_key(0.0, a.value);
                a.set_key(length, a.value);
            } else {
                a.value = a.keys.first().map_or(a.value, |k| k.v);
                a.keys.clear();
            }
        }
    });
    if !a.is_animated() {
        return;
    }
    let lane_len = a
        .keys
        .last()
        .map_or(length, |k| (k.t * 1.1).max(length))
        .max(1.0);
    let selected = keyframe_lane(ui, id, a, spec, lane_len, playhead);
    if let Some(i) = selected.filter(|i| *i < a.keys.len()) {
        ui.horizontal(|ui| {
            let (mut t, mut v) = (a.keys[i].t, a.keys[i].v);
            ui.label(RichText::new("Key at").weak().small());
            let mut changed = ui
                .add(
                    egui::DragValue::new(&mut t)
                        .range(0.0..=36_000.0)
                        .speed(0.02)
                        .fixed_decimals(2)
                        .suffix(" s"),
                )
                .changed();
            ui.label(RichText::new("is").weak().small());
            changed |= ui
                .add(
                    egui::DragValue::new(&mut v)
                        .range(spec.min..=spec.max)
                        .speed(range / 200.0)
                        .fixed_decimals(spec.decimals)
                        .suffix(spec.unit),
                )
                .changed();
            if changed {
                let at = a.move_key(i, t, v);
                ui.data_mut(|d| d.insert_temp(id.with("sel"), at));
            }
            let mut curve = a.keys.get(i).map_or(Curve::Linear, |k| k.curve);
            egui::ComboBox::from_id_salt(id.with("curve"))
                .selected_text(curve.label())
                .width(80.0)
                .show_ui(ui, |ui| {
                    for c in Curve::ALL {
                        ui.selectable_value(&mut curve, c, c.label());
                    }
                });
            if let Some(k) = a.keys.get_mut(i) {
                k.curve = curve;
            }
            if ui
                .small_button("Remove")
                .on_hover_text("Remove this keyframe")
                .clicked()
            {
                remove_key(a, i);
            }
        });
    }
}

/// Take keyframe `i` out; the last one going leaves the number fixed at its value.
fn remove_key(a: &mut Animated, i: usize) {
    if a.keys.len() <= 1 {
        a.value = a.keys.first().map_or(a.value, |k| k.v);
        a.keys.clear();
    } else {
        a.remove_key(i);
    }
}

/// The keyframes of `a` as a lane `len` seconds long: the curve they make, a
/// diamond for each, the cue's own time as a line. Returns the selected one.
fn keyframe_lane(
    ui: &mut Ui,
    id: egui::Id,
    a: &mut Animated,
    spec: &ParamSpec,
    len: f64,
    playhead: Option<f64>,
) -> Option<usize> {
    let (resp, painter) = ui.allocate_painter(
        Vec2::new(ui.available_width().max(120.0), 48.0),
        Sense::click_and_drag(),
    );
    let rect = resp.rect.shrink2(Vec2::new(8.0, 5.0));
    let range = (spec.max - spec.min).max(1e-6);
    let pos = |t: f64, v: f32| {
        pos2(
            rect.left() + (t / len) as f32 * rect.width(),
            rect.bottom() - ((v - spec.min) / range).clamp(0.0, 1.0) * rect.height(),
        )
    };
    let at = |p: egui::Pos2| {
        (
            within(
                f64::from(p.x - rect.left()) / f64::from(rect.width()) * len,
                0.0,
                len,
            ),
            spec.min + ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0) * range,
        )
    };
    let near = |a: &Animated, p: egui::Pos2| {
        a.keys
            .iter()
            .enumerate()
            .map(|(i, k)| (i, pos(k.t, k.v).distance(p)))
            .filter(|(_, d)| *d < 10.0)
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _)| i)
    };
    let sel_id = id.with("sel");
    let drag_id = id.with("drag");
    let mut selected: Option<usize> = ui.data(|d| d.get_temp(sel_id));
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(drag_id));

    let hover = resp.hover_pos();
    if resp.drag_started()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let i = near(a, p).unwrap_or_else(|| {
            let (t, v) = at(p);
            a.set_key(t, v)
        });
        dragging = Some(i);
        selected = Some(i);
    }
    if resp.dragged()
        && let (Some(i), Some(p)) = (dragging, resp.interact_pointer_pos())
    {
        let (t, v) = at(p);
        let now = a.move_key(i, t, v);
        dragging = Some(now);
        selected = Some(now);
    }
    if resp.drag_stopped() {
        dragging = None;
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        selected = Some(near(a, p).unwrap_or_else(|| {
            let (t, v) = at(p);
            a.set_key(t, v)
        }));
    }
    if resp.secondary_clicked()
        && let Some(p) = resp.interact_pointer_pos()
        && let Some(i) = near(a, p)
    {
        remove_key(a, i);
        selected = None;
    }
    ui.data_mut(|d| {
        match selected {
            Some(i) => {
                d.insert_temp(sel_id, i);
            }
            None => d.remove::<usize>(sel_id),
        }
        match dragging {
            Some(i) => {
                d.insert_temp(drag_id, i);
            }
            None => d.remove::<usize>(drag_id),
        }
    });

    // Draw.
    let visuals = ui.visuals();
    painter.rect_filled(resp.rect, 3.0, visuals.extreme_bg_color);
    let grid = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
    let step = if len > 60.0 {
        10.0
    } else if len > 20.0 {
        5.0
    } else {
        1.0
    };
    let mut t = 0.0;
    while t <= len + 1e-9 {
        let x = pos(t, spec.min).x;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], grid);
        t += step;
    }
    let line: Vec<egui::Pos2> = (0..=96)
        .map(|i| {
            let t = len * f64::from(i) / 96.0;
            pos(t, a.at(t))
        })
        .collect();
    painter.add(egui::Shape::line(line, Stroke::new(1.5, PLAYHEAD)));
    for (i, k) in a.keys.iter().enumerate() {
        let c = pos(k.t, k.v);
        let hot = selected == Some(i) || hover.is_some_and(|h| h.distance(c) < 10.0);
        let r = if hot { 6.0 } else { 4.5 };
        painter.add(egui::Shape::convex_polygon(
            vec![
                pos2(c.x, c.y - r),
                pos2(c.x + r, c.y),
                pos2(c.x, c.y + r),
                pos2(c.x - r, c.y),
            ],
            if selected == Some(i) {
                PLAYHEAD
            } else {
                Color32::from_gray(30)
            },
            Stroke::new(1.5, if hot { Color32::WHITE } else { PLAYHEAD }),
        ));
    }
    if let Some(t) = playhead {
        let x = pos(t.min(len), spec.min).x;
        painter.line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(1.5, Color32::WHITE),
        );
    }
    resp.on_hover_text(format!(
        "{} from {:.1} to {:.1}{} over {len:.0} s. Click to add a keyframe, drag to move one, \
         right-click to remove it.",
        spec.name, spec.min, spec.max, spec.unit
    ));
    selected
}

/// The timecode a timecode cue makes: what (MTC, LTC or both), where, from
/// when, how fast, how long.
fn timecode_out_inspector(
    ui: &mut Ui,
    t: &mut TimecodeCue,
    midi_outputs: &[String],
    audio_outputs: &[(AudioOutputId, String)],
) {
    use crate::show::TimecodeSends;
    egui::Grid::new("timecode_out")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Sends");
            egui::ComboBox::from_id_salt("tc_sends")
                .selected_text(t.sends.label())
                .show_ui(ui, |ui| {
                    for k in TimecodeSends::ALL {
                        ui.selectable_value(&mut t.sends, k, k.label());
                    }
                });
            ui.end_row();
            if t.sends.mtc() {
                ui.label("MIDI output");
                egui::ComboBox::from_id_salt("tc_out")
                    .selected_text(t.port.clone().unwrap_or_else(|| "Choose…".into()))
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for p in midi_outputs {
                            ui.selectable_value(&mut t.port, Some(p.clone()), p);
                        }
                    });
                ui.end_row();
            }
            if t.sends.ltc() {
                ui.label("LTC audio output");
                let name = |id: Option<AudioOutputId>| match id {
                    None => "The first".to_string(),
                    Some(id) => audio_outputs
                        .iter()
                        .find(|o| o.0 == id)
                        .map_or("(removed)".to_string(), |o| o.1.clone()),
                };
                egui::ComboBox::from_id_salt("tc_ltc_out")
                    .selected_text(name(t.ltc_output))
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut t.ltc_output, None, name(None));
                        for (id, n) in audio_outputs {
                            ui.selectable_value(&mut t.ltc_output, Some(*id), n);
                        }
                    });
                ui.end_row();
                ui.label("LTC channel");
                let mut ch = t.ltc_channel.saturating_add(1);
                if ui
                    .add(egui::DragValue::new(&mut ch).range(1..=64).speed(0.1))
                    .changed()
                {
                    t.ltc_channel = ch.saturating_sub(1);
                }
                ui.end_row();
                ui.label("LTC level");
                ui.add(
                    egui::DragValue::new(&mut t.ltc_db)
                        .range(-40.0..=0.0)
                        .speed(0.2)
                        .suffix(" dB"),
                );
                ui.end_row();
            }
            ui.label("Rate");
            egui::ComboBox::from_id_salt("tc_rate")
                .selected_text(t.rate.label())
                .show_ui(ui, |ui| {
                    for r in crate::timecode::Rate::ALL {
                        ui.selectable_value(&mut t.rate, r, r.label());
                    }
                });
            ui.end_row();
            if t.rate == crate::timecode::Rate::Fps2997 {
                ui.label("");
                ui.checkbox(&mut t.drop_frame, "Drop frame").on_hover_text(
                    "Leaves out two frame numbers each minute (but every tenth) so the \
                         clock keeps to the wall. Most 29.97 work counts drop frame.",
                );
                ui.end_row();
            }
            ui.label("Start at");
            ui.horizontal(|ui| {
                let fps = t.rate.nominal() as u8;
                for (v, max) in [
                    (&mut t.start.hours, 23),
                    (&mut t.start.minutes, 59),
                    (&mut t.start.seconds, 59),
                    (&mut t.start.frames, fps - 1),
                ] {
                    ui.add(egui::DragValue::new(v).range(0..=max).speed(0.2));
                    ui.label(":");
                }
            });
            ui.end_row();
            ui.label("Run for");
            secs(ui, &mut t.duration);
            ui.end_row();
        });
    t.start.frames = t.start.frames.min(t.rate.nominal() as u8 - 1);
    ui.label(
        RichText::new(
            "Makes timecode while the cue runs (0 seconds = until it is stopped): MIDI Time \
             Code on a MIDI output, LTC as sound on one channel of an audio output, or both, \
             for a lighting desk, a sound desk or a recorder to follow. Stopping the cue stops \
             the clock; pausing the show holds it. LTC is made sample by sample, so it keeps \
             to the sound device's clock exactly; MIDI Time Code is as steady as the \
             operating system lets a program be, within a millisecond or two.",
        )
        .weak(),
    );
}

/// What a send cue sends, and where.
fn send_inspector(ui: &mut Ui, s: &mut SendCue, midi_outputs: &[String]) {
    use crate::show::{NetworkOut, ProjectorOut};
    ui.horizontal(|ui| {
        let tabs = [
            (
                "OSC",
                matches!(s.target, SendTarget::Osc(_)),
                SendTarget::Osc(OscOut::default()),
            ),
            (
                "MIDI",
                matches!(s.target, SendTarget::Midi(_)),
                SendTarget::Midi(MidiOut::default()),
            ),
            (
                "Projector",
                matches!(s.target, SendTarget::Projector(_)),
                SendTarget::Projector(ProjectorOut::default()),
            ),
            (
                "TCP / UDP",
                matches!(s.target, SendTarget::Network(_)),
                SendTarget::Network(NetworkOut::default()),
            ),
            (
                "Program",
                matches!(s.target, SendTarget::Script(_)),
                SendTarget::Script(crate::show::ScriptOut::default()),
            ),
        ];
        for (label, selected, fresh) in tabs {
            if ui.selectable_label(selected, label).clicked() && !selected {
                s.target = fresh;
            }
        }
    });
    match &mut s.target {
        SendTarget::Projector(p) => projector_inspector(ui, p),
        SendTarget::Script(sc) => {
            egui::Grid::new("send_script")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Program");
                    ui.add(
                        egui::TextEdit::singleline(&mut sc.command)
                            .desired_width(260.0)
                            .hint_text("/usr/local/bin/lights-on"),
                    );
                    ui.end_row();
                    ui.label("Arguments");
                    ui.add(
                        egui::TextEdit::singleline(&mut sc.args)
                            .desired_width(260.0)
                            .hint_text("--scene 4 \"two words\""),
                    );
                    ui.end_row();
                });
            ui.label(
                RichText::new(format!(
                    "Runs the program when the cue fires, without a shell (no pipes or \
                     wildcards: name a script to do those). Quotes keep words together. It is \
                     stopped after 60 seconds, and a failure is shown in the log. It runs only \
                     if this computer allows it ({}).",
                    settings::PROGRAMS.path()
                ))
                .weak(),
            );
        }
        SendTarget::Network(n) => {
            egui::Grid::new("send_network")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("To");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut n.host).desired_width(150.0));
                        ui.label(":");
                        ui.add(
                            egui::DragValue::new(&mut n.port)
                                .range(1..=65535)
                                .speed(1.0),
                        );
                    });
                    ui.end_row();
                    ui.label("Over");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut n.tcp, true, "TCP");
                        ui.selectable_value(&mut n.tcp, false, "UDP");
                    });
                    ui.end_row();
                    ui.label("Send");
                    ui.add(
                        egui::TextEdit::singleline(&mut n.payload)
                            .desired_width(260.0)
                            .hint_text("PON\\r"),
                    );
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "For any device with a network control port. Type the text to send; \\r \
                     \\n \\t \\0 and \\xNN (hex, as in \\x02) are turned into those bytes, \\\\ \
                     into one backslash. TCP connects, sends and hangs up; the reply, if \
                     any, isn't read. Check your device's manual for what it expects.",
                )
                .weak(),
            );
        }
        SendTarget::Osc(o) => {
            egui::Grid::new("send_osc")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("To");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut o.host).desired_width(150.0));
                        ui.label(":");
                        ui.add(
                            egui::DragValue::new(&mut o.port)
                                .range(1..=65535)
                                .speed(1.0),
                        );
                    });
                    ui.end_row();
                    ui.label("Address");
                    ui.add(egui::TextEdit::singleline(&mut o.address).desired_width(220.0));
                    ui.end_row();
                    ui.label("Arguments");
                    ui.add(
                        egui::TextEdit::singleline(&mut o.args)
                            .desired_width(220.0)
                            .hint_text("1 0.5 \"some text\""),
                    );
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "Sent as one UDP packet when the cue fires. An IP address is safest: \
                     a name has to be looked up. Whole numbers go as integers, other \
                     numbers as floats, the rest as text.",
                )
                .weak(),
            );
            if !o.address.trim().starts_with('/') {
                ui.label(RichText::new("⚠ An OSC address starts with /").color(PREWAIT));
            }
        }
        SendTarget::Midi(m) => {
            egui::Grid::new("send_midi")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("MIDI output");
                    egui::ComboBox::from_id_salt("midi_out")
                        .selected_text(m.port.clone().unwrap_or_else(|| "Choose…".into()))
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for p in midi_outputs {
                                ui.selectable_value(&mut m.port, Some(p.clone()), p);
                            }
                        });
                    ui.end_row();
                    ui.label("Message");
                    egui::ComboBox::from_id_salt("midi_kind")
                        .selected_text(m.kind.label())
                        .show_ui(ui, |ui| {
                            for k in MidiKind::ALL {
                                ui.selectable_value(&mut m.kind, k, k.label());
                            }
                        });
                    ui.end_row();
                    let show_control = matches!(m.kind, MidiKind::ShowControl(_));
                    if show_control {
                        if let MidiKind::ShowControl(c) = m.kind
                            && c.takes_cue()
                        {
                            ui.label("Cue number");
                            ui.add(
                                egui::TextEdit::singleline(&mut m.cue)
                                    .desired_width(100.0)
                                    .hint_text("next cue"),
                            );
                            ui.end_row();
                        }
                    } else {
                        ui.label("Channel");
                        let mut ch = m.channel + 1;
                        ui.add(egui::DragValue::new(&mut ch).range(1..=16));
                        m.channel = ch - 1;
                        ui.end_row();
                        let (first, second) = match m.kind {
                            MidiKind::ControlChange => ("Controller", Some("Value")),
                            MidiKind::ProgramChange => ("Program", None),
                            _ => ("Note", Some("Velocity")),
                        };
                        ui.label(first);
                        ui.add(egui::DragValue::new(&mut m.data1).range(0..=127));
                        ui.end_row();
                        if let Some(second) = second {
                            ui.label(second);
                            ui.add(egui::DragValue::new(&mut m.data2).range(0..=127));
                            ui.end_row();
                        }
                    }
                });
            if matches!(m.kind, MidiKind::ShowControl(_)) {
                ui.label(
                    RichText::new(
                        "MIDI Show Control, to all devices: lighting and sound desks that \
                         understand it will GO, STOP, RESUME or LOAD their cue.",
                    )
                    .weak(),
                );
            }
        }
    }
    ui.label(RichText::new("Use ▶ Fire to try it.").weak());
}

/// A projector command: which projector, and what to tell it.
fn projector_inspector(ui: &mut Ui, p: &mut crate::show::ProjectorOut) {
    use crate::show::{ProjectorAction, input_name};
    egui::Grid::new("send_projector")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Projector");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut p.host).desired_width(150.0));
                ui.label(":");
                ui.add(
                    egui::DragValue::new(&mut p.port)
                        .range(1..=65535)
                        .speed(1.0),
                );
            });
            ui.end_row();
            ui.label("Password");
            ui.add(
                egui::TextEdit::singleline(&mut p.password)
                    .password(true)
                    .desired_width(150.0)
                    .hint_text("none"),
            );
            ui.end_row();
            ui.label("Command");
            let is_input = matches!(p.action, ProjectorAction::Input(_));
            egui::ComboBox::from_id_salt("projector_action")
                .selected_text(if is_input {
                    "Select input".to_string()
                } else {
                    p.action.label()
                })
                .show_ui(ui, |ui| {
                    for a in [
                        ProjectorAction::PowerOn,
                        ProjectorAction::PowerOff,
                        ProjectorAction::ShutterClosed,
                        ProjectorAction::ShutterOpen,
                    ] {
                        ui.selectable_value(&mut p.action, a, a.label());
                    }
                    if ui.selectable_label(is_input, "Select input").clicked() && !is_input {
                        p.action = ProjectorAction::Input(31);
                    }
                });
            ui.end_row();
            if let ProjectorAction::Input(code) = &mut p.action {
                ui.label("Input");
                egui::ComboBox::from_id_salt("projector_input")
                    .selected_text(input_name(*code))
                    .show_ui(ui, |ui| {
                        for kind in 1..=5u8 {
                            for n in 1..=3u8 {
                                let c = kind * 10 + n;
                                ui.selectable_value(code, c, input_name(c));
                            }
                        }
                    });
                ui.end_row();
            }
        });
    ui.label(
        RichText::new(
            "PJLink, the standard most projectors speak over the network (TCP port 4352). \
             Turn PJLink on in the projector's network settings. A projector refuses power \
             commands while it warms up or cools down: the cue's problem is shown in the \
             status bar. The password is saved in the show file as typed.",
        )
        .weak(),
    );
}

/// A camera's name as shown to the operator.
fn device_label(device: &str) -> String {
    if let Some(name) = crate::ndi::source_of(device) {
        return format!("NDI · {name}");
    }
    if let Some(name) = camera::decklink_name(device) {
        return format!("Blackmagic · {name}");
    }
    if let Some(target) = camera::screen_target(device) {
        return match target {
            "desktop" => "Screen · the whole desktop".to_string(),
            t if t.starts_with("title=") => format!("Window · {}", &t["title=".len()..]),
            n => format!("Screen · {n}"),
        };
    }
    if device.starts_with("/dev/")
        && let Some(name) = camera::v4l2_label(device)
    {
        return format!("{name} ({device})");
    }
    device.to_string()
}

/// Which camera a camera cue opens and in what mode; where, when and how it
/// shows is the shared media section.
fn camera_inspector(ui: &mut Ui, c: &mut CameraCue, engine: &mut Engine) {
    egui::Grid::new("camera")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Camera");
            ui.horizontal(|ui| {
                let selected = if c.device.is_empty() {
                    "(choose a camera)".to_string()
                } else {
                    device_label(&c.device)
                };
                egui::ComboBox::from_id_salt("camera_device")
                    .selected_text(selected)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for d in engine.cameras() {
                            ui.selectable_value(&mut c.device, d.clone(), device_label(d));
                        }
                    });
                if ui
                    .button("↻")
                    .on_hover_text("Look for cameras again")
                    .clicked()
                {
                    engine.refresh_cameras();
                }
            });
            ui.end_row();
            ui.label("Mode");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut c.width).range(16..=7680));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut c.height).range(16..=4320));
                ui.add(
                    egui::DragValue::new(&mut c.fps)
                        .range(1..=240)
                        .suffix(" fps"),
                );
            });
            ui.end_row();
            // Only a real camera or capture card has formats to choose between.
            if c.device != TEST_PATTERN_DEVICE
                && camera::screen_target(&c.device).is_none()
                && crate::ndi::source_of(&c.device).is_none()
                && camera::decklink_name(&c.device).is_none()
            {
                ui.label("Format");
                egui::ComboBox::from_id_salt("camera_format")
                    .selected_text(c.format.label())
                    .show_ui(ui, |ui| {
                        for f in CaptureFormat::ALL {
                            ui.selectable_value(&mut c.format, f, f.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "What to ask the device for. Automatic leaves it to the system; a \
                         capture card's 4K or 60 fps modes are often offered in only some \
                         formats (try NV12 or Motion-JPEG if a mode won't open).",
                    );
                ui.end_row();
            }
        });
    // Ask the device what it offers, for a real camera or capture card.
    if c.device != TEST_PATTERN_DEVICE
        && !c.device.is_empty()
        && camera::screen_target(&c.device).is_none()
        && crate::ndi::source_of(&c.device).is_none()
    {
        let device = c.device.clone();
        ui.horizontal(|ui| {
            if ui
                .button("Modes…")
                .on_hover_text(
                    "Ask the device which sizes, frame rates and formats it offers, then pick one",
                )
                .clicked()
            {
                engine.query_camera_modes(&device);
            }
            match engine.camera_modes(&device).map(|m| m.cloned()) {
                Some(None) => {
                    ui.spinner();
                    ui.label("Asking the device…");
                }
                Some(Some(Err(e))) => {
                    ui.label(RichText::new(e).small().color(PREWAIT));
                }
                _ => {}
            }
        });
        if let Some(Some(Ok(modes))) = engine.camera_modes(&device).map(|m| m.cloned()) {
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .id_salt("camera_modes")
                .show(ui, |ui| {
                    for m in &modes {
                        let format = m.format().unwrap_or(CaptureFormat::Auto);
                        let current = c.width == m.width
                            && c.height == m.height
                            && (m.fps == 0 || c.fps == m.fps)
                            && (m.format_name.is_empty() || c.format == format);
                        if ui.selectable_label(current, m.label()).clicked() {
                            c.width = m.width;
                            c.height = m.height;
                            if m.fps > 0 {
                                c.fps = m.fps;
                            }
                            if !m.format_name.is_empty() {
                                c.format = format;
                            }
                            if !m.code.is_empty() {
                                c.mode_code = m.code.clone();
                            }
                        }
                    }
                });
        }
    }
    ui.label(
        RichText::new(
            "The mode must be one the camera supports. The camera opens when the cue is next \
             in line, so GO is instant; one cue at a time can use a given camera. On a Mac only \
             the raw formats can be asked for.",
        )
        .weak(),
    );
    if c.device == TEST_PATTERN_DEVICE {
        ui.label(
            RichText::new("A moving test picture, for trying a camera cue without a camera.")
                .weak(),
        );
    }
    if camera::decklink_name(&c.device).is_some() {
        if camera::decklink_supported() {
            ui.label(
                RichText::new(
                    "A Blackmagic card is asked for its mode by name: press Modes… and pick one \
                     (the size and rate above follow it), or leave it to detect what it is sent.",
                )
                .weak(),
            );
        } else {
            ui.label(
                RichText::new(camera::DECKLINK_UNSUPPORTED)
                    .small()
                    .color(PREWAIT),
            );
        }
    }
    if camera::screen_target(&c.device).is_some() {
        ui.label(
            RichText::new(
                "A picture of the screen, to take in what another program shows (a Spout or \
                 Syphon sender's output, a media server's window): put that program's output \
                 on a screen of its own, or in a window you can see, and capture it here. Set \
                 the mode to the screen's shape. The capture is the screen as it is drawn, so \
                 NewQ's own outputs must not be on the screen it captures.",
            )
            .weak(),
        );
    }
    if cfg!(windows) {
        // A window can only be asked for by name.
        let mut title = camera::screen_target(&c.device)
            .and_then(|t| t.strip_prefix("title="))
            .unwrap_or("")
            .to_string();
        ui.horizontal(|ui| {
            ui.label("Capture the window titled");
            if ui
                .add(egui::TextEdit::singleline(&mut title).desired_width(180.0))
                .changed()
            {
                c.device = if title.trim().is_empty() {
                    String::new()
                } else {
                    format!("{}title={}", camera::SCREEN_PREFIX, title.trim())
                };
            }
        });
    }
    if crate::ndi::source_of(&c.device).is_some() {
        ui.label(
            RichText::new(
                "An NDI source: the picture is scaled to the mode above (its native size is \
                 best). Picture only, no sound. If the source isn't found or the runtime \
                 is missing, the cue says so when it starts.",
            )
            .weak(),
        );
    } else if !crate::ndi::runtime_installed() {
        ui.label(
            RichText::new(
                "NDI sources are listed here too once the NDI Runtime (ndi.video) is installed.",
            )
            .weak()
            .small(),
        );
    }
}

/// Which audio input a live audio cue plays, and from which channel.
/// What *Play its sound* does, said where it is ticked.
pub const CAMERA_SOUND_WORDS: &str = "Plays the source's sound with its picture, on the audio \
     output below at the cue's volume, faded with it. An NDI source's sound and a Blackmagic \
     card's embedded sound come with the picture; any other camera's comes from the sound input \
     chosen here (a capture device's own, a microphone). The sound is kept to a tenth of a second \
     behind at most: a source whose clock runs fast loses a little now and then, one that runs \
     slow leaves short gaps, and neither drifts from its picture.";

/// A camera cue's sound: whether it plays, and for a camera with no sound of
/// its own, the input it comes in on.
fn camera_sound_inspector(ui: &mut Ui, c: &mut CameraCue, st: &UiState) {
    use crate::media::live_sound::SoundFrom;
    egui::Grid::new("camera_sound")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Sound");
            ui.checkbox(&mut c.sound, "Play its sound")
                .on_hover_text(CAMERA_SOUND_WORDS);
            ui.end_row();
            if !c.sound {
                return;
            }
            match SoundFrom::of(&c.device) {
                SoundFrom::WithPicture => {
                    ui.label("");
                    ui.label(RichText::new("Comes with the picture").weak());
                    ui.end_row();
                }
                SoundFrom::None => {
                    ui.label("");
                    ui.label(
                        RichText::new(
                            "A screen has no sound to take here: a Live audio cue can play \
                             a sound input",
                        )
                        .color(PREWAIT),
                    );
                    ui.end_row();
                }
                SoundFrom::Input => {
                    ui.label("Sound from");
                    let selected = c
                        .sound_input
                        .clone()
                        .unwrap_or_else(|| "System default".into());
                    egui::ComboBox::from_id_salt("camera_sound_input")
                        .selected_text(selected)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut c.sound_input, None, "System default");
                            for d in &st.audio_input_devices {
                                ui.selectable_value(&mut c.sound_input, Some(d.clone()), d);
                            }
                        });
                    ui.end_row();
                    ui.label("Its channels");
                    ui.horizontal(|ui| {
                        let mut first = c.sound_channel + 1;
                        ui.add(egui::DragValue::new(&mut first).range(1..=64))
                            .on_hover_text("The first input channel: left, and the next is right");
                        c.sound_channel = first.saturating_sub(1);
                        ui.label(RichText::new(format!("and {}", c.sound_channel + 2)).weak());
                    });
                    ui.end_row();
                }
            }
        });
}

fn live_audio_inspector(ui: &mut Ui, c: &mut LiveAudioCue, st: &UiState) {
    egui::Grid::new("live_audio")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Input");
            let selected = c.device.clone().unwrap_or_else(|| "System default".into());
            egui::ComboBox::from_id_salt("live_audio_device")
                .selected_text(selected)
                .width(260.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut c.device, None, "System default");
                    for d in &st.audio_input_devices {
                        let label = if audio::is_dante(d) {
                            format!("{d}  (Dante)")
                        } else {
                            d.clone()
                        };
                        ui.selectable_value(&mut c.device, Some(d.clone()), label);
                    }
                });
            ui.end_row();
            ui.label("Channels");
            ui.horizontal(|ui| {
                let mut first = c.input_channel + 1;
                ui.add(egui::DragValue::new(&mut first).range(1..=64))
                    .on_hover_text("The first input channel: left, and the next is right");
                c.input_channel = first.saturating_sub(1);
                ui.label(RichText::new(format!("and {}", c.input_channel + 2)).weak());
            });
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "Plays what the input hears on the audio output below, from when the cue starts. \
             If the input and the output are on different clocks a little may be dropped now \
             and then; on one Dante device they stay together. Starting opens the input, \
             which takes a moment.",
        )
        .weak(),
    );
}

/// The part of a shape cue's inspector that is about the shape; the rest is the
/// shared media section.
fn shape_inspector(ui: &mut Ui, s: &mut ShapeCue) {
    egui::Grid::new("shape_style")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Shape");
            egui::ComboBox::from_id_salt("shape_kind")
                .selected_text(s.shape.label())
                .show_ui(ui, |ui| {
                    for k in ShapeKind::ALL {
                        ui.selectable_value(&mut s.shape, k, k.label());
                    }
                });
            ui.end_row();
            let pct = |ui: &mut Ui, v: &mut f32| {
                let mut p = *v * 100.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut p)
                            .speed(0.2)
                            .range(0.0..=400.0)
                            .suffix("% of height"),
                    )
                    .changed()
                {
                    *v = p / 100.0;
                }
            };
            if s.shape.has_width() {
                ui.label("Width");
                pct(ui, &mut s.width);
                ui.end_row();
                ui.label("Height");
            } else {
                ui.label("Size");
            }
            pct(ui, &mut s.height);
            ui.end_row();
            if s.shape == ShapeKind::Star {
                ui.label("Points");
                let mut n = s.points;
                if ui
                    .add(
                        egui::DragValue::new(&mut n)
                            .range(crate::shape::MIN_POINTS..=crate::shape::MAX_POINTS),
                    )
                    .changed()
                {
                    s.points = n;
                }
                ui.end_row();
            }
            ui.label("Colour");
            let [r, g, b, a] = s.color;
            let mut c = Color32::from_rgba_unmultiplied(r, g, b, a);
            if ui.color_edit_button_srgba(&mut c).changed() {
                s.color = c.to_srgba_unmultiplied();
            }
            ui.end_row();
        });
    ui.label(
        RichText::new(
            "Drawn in the middle of the display. Use the cue's geometry to move or scale it, \
             and the colour's opacity to make it see-through.",
        )
        .weak(),
    );
}

/// What the text shows: typed words, the time of day or a speaker timer.
fn source_inspector(ui: &mut Ui, t: &mut TextCue) {
    use crate::show::TextSource;
    let kind = |s: &TextSource| match s {
        TextSource::Static => "Typed text",
        TextSource::Clock { .. } => "Clock",
        TextSource::Timer { .. } => "Speaker timer",
    };
    egui::Grid::new("text_source")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Shows");
            egui::ComboBox::from_id_salt("text_source_kind")
                .selected_text(kind(&t.source))
                .show_ui(ui, |ui| {
                    let was = t.source;
                    let options = [
                        TextSource::Static,
                        TextSource::Clock {
                            hour24: true,
                            seconds: false,
                        },
                        TextSource::Timer {
                            total: 600.0,
                            up: false,
                            warn: 60.0,
                        },
                    ];
                    for o in options {
                        let selected = std::mem::discriminant(&was) == std::mem::discriminant(&o);
                        if ui.selectable_label(selected, kind(&o)).clicked() && !selected {
                            t.source = o;
                            if o.is_live() && !t.text.contains(crate::live_text::PLACEHOLDER) {
                                t.text = crate::live_text::PLACEHOLDER.into();
                            }
                        }
                    }
                });
            ui.end_row();
            match &mut t.source {
                TextSource::Static => {}
                TextSource::Clock { hour24, seconds } => {
                    ui.label("Format");
                    ui.horizontal(|ui| {
                        ui.checkbox(hour24, "24-hour");
                        ui.checkbox(seconds, "Seconds");
                    });
                    ui.end_row();
                }
                TextSource::Timer { total, up, warn } => {
                    ui.label("Direction");
                    ui.horizontal(|ui| {
                        ui.selectable_value(up, false, "Count down");
                        ui.selectable_value(up, true, "Count up");
                    });
                    ui.end_row();
                    ui.label(if *up { "Limit" } else { "From" });
                    let mut mins = *total / 60.0;
                    if ui
                        .add(
                            egui::DragValue::new(&mut mins)
                                .speed(0.1)
                                .range(0.0..=600.0)
                                .suffix(" min"),
                        )
                        .changed()
                    {
                        *total = (mins * 60.0).round();
                    }
                    ui.end_row();
                    if !*up {
                        ui.label("Amber at");
                        ui.add(
                            egui::DragValue::new(warn)
                                .speed(1.0)
                                .range(0.0..=3600.0)
                                .suffix(" s left"),
                        );
                        ui.end_row();
                    }
                }
            }
        });
    if t.source.is_live() {
        ui.label(
            RichText::new(
                "It runs while the cue plays and pauses with the show. A timer turns \
                 red at zero and counts the overrun.",
            )
            .weak(),
        );
    }
}

/// A percentage field for a fraction (0.25 shows as 25%).
/// Which end of the played part a drag on the waveform moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrimHandle {
    In,
    Out,
}

/// The shortest played part the handles allow, in seconds.
const MIN_TRIM: f64 = 0.05;

/// The handle nearest to time `t`. With no out point the out handle is at the
/// end of the file.
fn nearest_handle(t: f64, start: f64, end: Option<f64>, duration: f64) -> TrimHandle {
    let out = end.unwrap_or(duration);
    if (t - start).abs() <= (t - out).abs() {
        TrimHandle::In
    } else {
        TrimHandle::Out
    }
}

/// Move a handle to time `t`, keeping the in point before the out point and
/// both inside the file. An out point at the very end of the file is no out
/// point at all. Returns the new in point and out point.
fn move_handle(
    handle: TrimHandle,
    t: f64,
    start: f64,
    end: Option<f64>,
    duration: f64,
) -> (f64, Option<f64>) {
    let out = end.unwrap_or(duration);
    match handle {
        TrimHandle::In => (within(t, 0.0, (out - MIN_TRIM).max(0.0)), end),
        TrimHandle::Out => {
            let new = within(t, (start + MIN_TRIM).min(duration), duration);
            (start, (new < duration - 0.02).then_some(new))
        }
    }
}

/// The sound of a media cue, with the played part marked: drag the yellow
/// ends to set the in and out points by eye (click moves the nearer one).
/// How many channels the cue's file has (2 if not known yet).
fn engine_channels(engine: &mut Engine, file: &Path) -> usize {
    match engine.probe_state(file) {
        ProbeState::Ready(i) if i.audio_channels > 0 => usize::from(i.audio_channels),
        _ => 2,
    }
}

/// The crosspoint grid: a row for each channel of the file, a column for each
/// channel of the device. Click a dot to connect; drag the level; right-click
/// a level to disconnect.
fn audio_matrix(ui: &mut Ui, m: &mut MediaCue, rows: usize, cols: usize) {
    ui.label(
        RichText::new("Audio matrix (dB; right-click a level to remove it)")
            .small()
            .weak(),
    );
    audio_buses::crosspoint_grid(ui, "Cue matrix", &mut m.matrix, rows, cols, "In");
}

/// Colour correction and the chroma key of a visual cue; edits apply live.
fn color_inspector(ui: &mut Ui, c: &mut ColorAdjust) {
    egui::Grid::new("colour_adjust")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Brightness");
            ui.add(egui::Slider::new(&mut c.brightness, -1.0..=1.0));
            ui.end_row();
            ui.label("Contrast");
            ui.add(egui::Slider::new(&mut c.contrast, 0.0..=2.0));
            ui.end_row();
            ui.label("Saturation");
            ui.add(egui::Slider::new(&mut c.saturation, 0.0..=2.0));
            ui.end_row();
            ui.label("Hue");
            ui.add(egui::Slider::new(&mut c.hue, -180.0..=180.0).suffix("°"));
            ui.end_row();
            ui.label("Chroma key");
            let mut on = c.key.is_some();
            ui.checkbox(&mut on, "Make a colour clear").on_hover_text(
                "For a green or blue screen: the chosen colour becomes transparent, \
                     so what is under this cue shows through.",
            );
            if on && c.key.is_none() {
                c.key = Some(ChromaKey::default());
            } else if !on {
                c.key = None;
            }
            ui.end_row();
            if let Some(k) = &mut c.key {
                ui.label("Screen colour");
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut k.color);
                    if ui.small_button("Green").clicked() {
                        k.color = [0, 255, 0];
                    }
                    if ui.small_button("Blue").clicked() {
                        k.color = [0, 0, 255];
                    }
                });
                ui.end_row();
                ui.label("Tolerance");
                ui.add(egui::Slider::new(&mut k.tolerance, 0.0..=0.6))
                    .on_hover_text("How far from the screen colour is made fully clear.");
                ui.end_row();
                ui.label("Softness");
                ui.add(egui::Slider::new(&mut k.softness, 0.0..=0.4))
                    .on_hover_text("A soft edge, where the picture fades back in.");
                ui.end_row();
                ui.label("Spill");
                ui.add(egui::Slider::new(&mut k.spill, 0.0..=1.0))
                    .on_hover_text("Removes the screen colour's tint from what is kept.");
                ui.end_row();
            }
        });
    if ui
        .add_enabled(!c.is_default(), egui::Button::new("Reset"))
        .clicked()
    {
        *c = ColorAdjust::default();
    }
}

/// A wipe's way and soft edge (`show::wipes`), shown only for a wipe: the
/// ways its shape has, and the edge as a share of its travel. A way this
/// NewQ doesn't know (a newer one's) is kept until another is chosen.
fn wipe_rows(ui: &mut Ui, shape: crate::show::WipeShape, look: &mut crate::show::WipeLook) {
    ui.label("Direction");
    let now = look.direction_for(shape);
    let mut way = now;
    egui::ComboBox::from_id_salt("wipe_direction")
        .selected_text(way.label())
        .show_ui(ui, |ui| {
            for &w in shape.directions() {
                ui.selectable_value(&mut way, w, w.label());
            }
        });
    if way != now {
        look.direction = way;
    }
    ui.end_row();
    ui.label("Soft edge");
    let mut soft = look.soft();
    percent(ui, &mut soft, 0.2).on_hover_text(
        "How wide the wipe's edge fades, as a share of the way it travels (0: a hard edge)",
    );
    if soft != look.soft() {
        look.soft = soft.clamp(0.0, crate::show::wipes::MAX_SOFT);
    }
    ui.end_row();
}

fn percent(ui: &mut Ui, v: &mut f32, speed: f64) -> egui::Response {
    let mut p = *v * 100.0;
    let r = ui.add(egui::DragValue::new(&mut p).speed(speed).suffix("%"));
    if r.changed() {
        *v = p / 100.0;
    }
    r
}

/// Position, scale, rotation and crop of a visual cue on its output.
fn geometry_inspector(ui: &mut Ui, t: &mut LayerTransform) {
    let uniform_id = ui.id().with("uniform_scale");
    let mut uniform = ui.data_mut(|d| *d.get_temp_mut_or(uniform_id, true));
    egui::Grid::new("geometry_grid")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Position");
            ui.horizontal(|ui| {
                percent(ui, &mut t.x, 0.2)
                    .on_hover_text("Across, as a share of the display's width");
                percent(ui, &mut t.y, 0.2)
                    .on_hover_text("Down, as a share of the display's height");
            });
            ui.end_row();
            ui.label("Scale");
            ui.horizontal(|ui| {
                if percent(ui, &mut t.scale_x, 0.5)
                    .on_hover_text("Negative values mirror the picture")
                    .changed()
                    && uniform
                {
                    t.scale_y = t.scale_x;
                }
                ui.add_enabled_ui(!uniform, |ui| percent(ui, &mut t.scale_y, 0.5));
                ui.checkbox(&mut uniform, "Together");
            });
            ui.end_row();
            ui.label("Rotation");
            ui.add(
                egui::DragValue::new(&mut t.rotation)
                    .speed(0.5)
                    .suffix("°")
                    .range(-360.0..=360.0),
            )
            .on_hover_text("Clockwise, about the middle of the picture");
            ui.end_row();
            ui.label("Crop");
            ui.horizontal(|ui| {
                for (side, name) in ["left", "top", "right", "bottom"].iter().enumerate() {
                    ui.label(RichText::new(name[..1].to_uppercase()).weak());
                    percent(ui, &mut t.crop[side], 0.2)
                        .on_hover_text(format!("Cut from the {name}"));
                    t.crop[side] = t.crop[side].clamp(0.0, 0.95);
                }
            });
            ui.end_row();
        });
    ui.data_mut(|d| d.insert_temp(uniform_id, uniform));
    if !t.is_identity() && ui.small_button("Reset geometry").clicked() {
        *t = LayerTransform::default();
    }
}

fn media_dialog(ty: CueType) -> rfd::FileDialog {
    let d = rfd::FileDialog::new();
    match ty {
        CueType::Video => d.add_filter(
            "Video",
            &[
                "mp4", "mov", "mkv", "avi", "webm", "m4v", "mpg", "mpeg", "mxf", "wmv", "ts", "gif",
            ],
        ),
        CueType::Image => d.add_filter(
            "Image",
            &[
                "png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "tga", "dpx", "exr",
            ],
        ),
        CueType::Audio => d.add_filter(
            "Audio",
            &[
                "wav", "mp3", "aif", "aiff", "flac", "ogg", "m4a", "aac", "opus",
            ],
        ),
        CueType::Shader => d.add_filter("WGSL shader", &["wgsl"]),
        CueType::Text | CueType::Clock | CueType::Timer => {
            d.add_filter("Font", &crate::fonts::EXTENSIONS)
        }
        _ => d,
    }
    .add_filter("All files", &["*"])
}

fn show_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("NewQ show", &[SHOW_EXTENSION])
}

/// The show is on the disk at `path`, as `snapshot`.
fn saved(st: &mut UiState, path: PathBuf, snapshot: Option<String>) {
    // What was kept as a recovery copy, for the old name and the new, is now
    // saved. (Not waited for: an autosave still being written to the same
    // slow disk would hold the show up.)
    recovery::clear_in_background(st.show_path.as_deref());
    recovery::clear_in_background(Some(&path));
    newer_file::saved(st);
    st.show_path = Some(path);
    st.saved_json = snapshot;
}

/// Say that a save failed, in the window, until the operator has read it
/// (`leave::save_failed_window`). Waiting for them to read it would stop the
/// show, so it is not a system dialog (and the status bar says it too).
fn tell_save_failed(st: &mut UiState, why: &str) {
    st.save_failed = Some(why.to_string());
}

/// Start writing the show to `path` on a thread of its own. One save at a
/// time: one asked for while another is being written is kept (the latest of
/// them, with the show as it is now) and started when that one has finished,
/// so a Save As made meanwhile is never lost.
fn start_save(show: &Show, engine: &mut Engine, st: &mut UiState, path: PathBuf) {
    let next = NextSave {
        path,
        copy: show.clone(),
        snapshot: serde_json::to_string(show).ok(),
    };
    if st.saving.is_some() {
        engine.log(format!(
            "Still saving: {} is written as soon as that has finished",
            next.path.display()
        ));
        st.save_next = Some(next);
        return;
    }
    begin_save(st, next);
}

/// Write `job` on a thread of its own.
fn begin_save(st: &mut UiState, job: NextSave) {
    let NextSave {
        path,
        copy,
        snapshot,
    } = job;
    let (tx, done) = std::sync::mpsc::channel();
    let to = path.clone();
    #[cfg(test)]
    let hold = st.save_hold.clone();
    let spawned = std::thread::Builder::new()
        .name("save".into())
        .spawn(move || {
            #[cfg(test)]
            if let Some(hold) = hold {
                hold();
            }
            let _ = tx.send(copy.save(&to).map_err(|e| format!("{e:#}")));
        });
    if spawned.is_ok() {
        st.saving = Some(SaveJob {
            path,
            done,
            snapshot,
        });
    }
}

/// Take the result of the save being written, when it is in.
fn poll_save(ctx: &egui::Context, engine: &mut Engine, st: &mut UiState) {
    let Some(job) = &st.saving else { return };
    let result = match job.done.try_recv() {
        Ok(r) => r,
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("the save stopped".into()),
    };
    let Some(job) = st.saving.take() else { return };
    match result {
        Ok(()) => saved(st, job.path, job.snapshot),
        Err(why) => {
            engine.problem(format!("Could not save the show: {why}"));
            tell_save_failed(st, &why);
        }
    }
    // The save asked for meanwhile, if any.
    if let Some(next) = st.save_next.take() {
        begin_save(st, next);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

fn load_into(
    new: Show,
    path: Option<PathBuf>,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
) {
    engine.stop_all(0.0);
    *show = new;
    engine.show_opened();
    // The override controls are per run: every master back to normal, so a
    // sound pulled down for one show is never carried into the next.
    engine.masters_reset();
    engine.forget_lists();
    engine.playhead = show.cues.first().map(|c| c.id);
    st.selected = engine.playhead;
    st.forget_multi();
    st.show_epoch += 1;
    // Another show: the paste dialog closes; the copy is kept, as from
    // another show (its routing names that show's displays and outputs).
    st.inspector.close_dialog();
    newer_file::opened(st, show, path.as_deref(), engine);
    st.show_path = path;
    st.saved_json = serde_json::to_string(show).ok();
    st.check_media(show);
    // A different show has a history of its own.
    if let Some(json) = &st.saved_json {
        st.history.reset(json.clone());
    }
}

/// Do what a remote message asks for, as if the operator had done it.
/// A forward or back button: a presenter's remote, or the arrow keys in show
/// mode. GO fires the next cue (or, in a slide show that advances on GO, shows
/// the next slide), or resumes after a pause. Back shows the slide before in
/// such a slide show; otherwise it pauses everything, and Back again fades
/// everything out and stops.
/// The Space key (`hovered`: the timeline of the editor the pointer is over, if
/// any): on a timeline being worked on (`timeline::space_target`: the editor
/// that holds the keys, else a timeline list being shown) its play/pause, as
/// its toolbar's (`timeline::space_action`); anywhere else GO.
pub fn space_key(
    hovered: Option<crate::timeline::TimelineKey>,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
) {
    match timeline::space_target(show, engine, st, hovered) {
        Some(key) => {
            let a = timeline::space_action(show, engine, key);
            timeline::apply(a, show, engine, st);
        }
        None => apply(Action::Go, show, engine, st),
    }
}

/// Lets a GO through unless one was let through within the show's
/// `go_guard_ms` before it: the GO key, the GO button, a remote's or the web
/// remote's GO all come through `Action::Go`, so one guard covers them all.
/// A GO a show network's primary has already timed (`Engine::net_apply`)
/// never comes here, so a follower never drops one.
#[derive(Default)]
pub struct GoGuard {
    /// When the last GO was let through.
    last: Option<std::time::Instant>,
    /// Tests: the time it is (else the clock's).
    #[cfg(test)]
    pub now: Option<std::time::Instant>,
}

impl GoGuard {
    fn now(&self) -> std::time::Instant {
        #[cfg(test)]
        if let Some(t) = self.now {
            return t;
        }
        std::time::Instant::now()
    }

    /// Whether a GO now goes ahead, `within_ms` being the show's guard (0 =
    /// off). A GO turned away doesn't move the guard on, so a button held
    /// bouncing can't keep GO shut.
    pub fn lets_through(&mut self, within_ms: u32) -> bool {
        let now = self.now();
        let guarded = within_ms > 0
            && self.last.is_some_and(|last| {
                now.saturating_duration_since(last)
                    <= std::time::Duration::from_millis(u64::from(within_ms))
            });
        if !guarded {
            self.last = Some(now);
        }
        !guarded
    }
}

/// The audition key's modifiers: Ctrl+Shift (Cmd+Shift on a Mac), with A.
const AUDITION_KEYS: egui::Modifiers = egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT);

/// The 0 key and the GO button: GO.
pub fn go_key(show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    apply(Action::Go, show, engine, st);
}

/// The cue a key fires as its hotkey, wherever the playhead is: the same in
/// the main window (`keyboard`) and the output windows (`output_key`). None
/// with Ctrl/Cmd or Alt held, or while a hotkey is being learned. In show and
/// edit mode alike.
pub fn hotkey_cue(show: &Show, st: &UiState, key: Key, mods: egui::Modifiers) -> Option<CueId> {
    if st.capture_hotkey.is_some() || mods.command || mods.alt {
        return None;
    }
    show.cue_for_hotkey(key.name())
}

/// A key pressed in an output window (`app.rs::handle_output_key`), as in the
/// main window: a cue's hotkey first (so a cue on 0 beats GO there too), then
/// Space (`space_key`), 0 (GO), Esc (panic) and, in show mode, the arrows and
/// Page Up/Down as a presenter remote's buttons. Whether it did something.
pub fn output_key(
    key: Key,
    mods: egui::Modifiers,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
) -> bool {
    if let Some(id) = hotkey_cue(show, st, key, mods) {
        apply(Action::FireCue(id), show, engine, st);
        return true;
    }
    match key {
        // Ctrl+Shift+A auditions here too.
        Key::A if mods.command && mods.shift && !mods.alt => {
            apply(Action::AuditionSelected, show, engine, st)
        }
        Key::Space => space_key(None, show, engine, st),
        Key::Num0 => go_key(show, engine, st),
        Key::Escape => apply(Action::Panic, show, engine, st),
        Key::ArrowRight | Key::PageDown if st.show_mode => {
            remote_button(Button::Go, show, engine, st)
        }
        Key::ArrowLeft | Key::PageUp if st.show_mode => {
            remote_button(Button::Back, show, engine, st)
        }
        _ => return false,
    }
    true
}

pub fn remote_button(button: Button, show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    // A pause is let go of or ended the same way whatever is on.
    if !engine.paused && button == Button::Back && engine.deck_step(show, false) != DeckStep::NoDeck
    {
        return;
    }
    let playing = !engine.active.is_empty();
    let since = st.clicker_paused_at.map(|t| t.elapsed());
    match crate::clicker::decide(button, engine.paused, playing, since, BACK_GUARD) {
        Do::Go => apply(Action::Go, show, engine, st),
        Do::Pause => {
            engine.set_paused(true);
            st.clicker_paused_at = Some(std::time::Instant::now());
            engine.log("Paused (Back); Back again fades out and stops, GO resumes");
        }
        Do::Resume => {
            engine.set_paused(false);
            engine.log("Resumed (GO)");
        }
        // Esc's way: it lets go of the pause, fades everything out and
        // stops, and a second press stops at once.
        Do::FadeOut => stop_everything(show, engine, st, HouseStop::Panic),
        Do::Nothing => {}
    }
}

/// How the house stops (`stop_everything`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HouseStop {
    /// Esc, STOP ALL, a presenter remote's last Back: fade out (again: at once).
    Panic,
    /// OSC /stop, MSC STOP, the web remote's STOP ALL: at once.
    Now,
}

/// Every stop-all and panic of the house: it stops every audition too, so no
/// way of stopping the show leaves one playing.
pub fn stop_everything(show: &Show, engine: &mut Engine, st: &mut UiState, how: HouseStop) {
    match how {
        HouseStop::Panic => engine.panic(show),
        HouseStop::Now => engine.stop_all(0.0),
    }
    st.audition.stop_all();
}

pub fn run_remote(cmd: Command, show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    // It may change the show; look at it again soon.
    st.json_stale = true;
    let find = |show: &Show, n: &str| {
        show.cues
            .iter()
            .find(|c| c.number == n.trim())
            .map(|c| c.id)
    };
    match cmd {
        Command::Go => apply(Action::Go, show, engine, st),
        Command::GoList(n) => apply(Action::GoList(n), show, engine, st),
        Command::SelectList(n) => {
            if let Some(&l) = show.list_ids().get((n as usize).saturating_sub(1)) {
                apply(Action::SelectList(l), show, engine, st);
            }
        }
        Command::Clicker(button) => remote_button(button, show, engine, st),
        Command::Panic => apply(Action::Panic, show, engine, st),
        Command::StopAll => stop_everything(show, engine, st, HouseStop::Now),
        Command::Pause => engine.set_paused(true),
        Command::Resume => engine.set_paused(false),
        Command::PlayheadNext | Command::PlayheadPrevious => {
            // Over whole groups, through a "start first and enter" group's children.
            let here = engine.playhead.and_then(|id| show.cue_index(id)).map(|i| {
                if show.playhead_stop(i) {
                    i
                } else {
                    show.top_index(i)
                }
            });
            let next = show.playhead_step(here, cmd == Command::PlayheadNext);
            if let Some(i) = next {
                let id = show.cues[i].id;
                select(show, st, engine, Some(id));
                st.scroll_to_selected = true;
            }
        }
        Command::Timecode(tc, rate) => engine.on_timecode(show, tc, rate),
        Command::TimecodeLocate(tc, rate) => engine.on_timecode_locate(tc, rate),
        Command::Ltc(tc, rate, drop, late) => {
            engine.on_code_late(show, crate::timecode::Source::Ltc, tc, rate, drop, late)
        }
        Command::Timeline { timeline, does } => {
            crate::remote::run_timeline(show, engine, &timeline, &does)
        }
        Command::Fader { channel, cc, value } => {
            crate::outside::midi_command(show, engine, st, channel, cc, value)
        }
        Command::Variant { set, choice } => {
            // The show takes it; the engine follows (on a primary, at the
            // same shared time on every computer: `follow_show_choices`).
            let found = show.variant_set_called(&set).and_then(|s| {
                let c = show.variant_set(s)?.choice_called(&choice);
                Some((s, c))
            });
            match found {
                Some((s, Some(c))) => variants_ui::switch(show, engine, st, s, c),
                Some((_, None)) => engine.log(format!(
                    "Remote: no choice {choice:?} in variant set {set:?}"
                )),
                None => engine.log(format!("Remote: there is no variant set {set:?}")),
            }
        }
        Command::Master { which, does } => {
            if let Err(why) = overrides::remote(show, engine, st, &which, &does) {
                engine.log(format!("Remote: {why}"));
            }
        }
        Command::Note(note) => {
            // A note bound to a cue fires it; otherwise it names a cue number.
            let id = show
                .cue_for_note(note)
                .or_else(|| find(show, &note.to_string()));
            match id {
                Some(id) => engine.fire(show, id),
                None => engine.log(format!("Remote: no cue for MIDI note {note}")),
            }
        }
        Command::Arm(_) | Command::Disarm(_) | Command::Flag(..) => {
            if let Err(why) = remote_edit(&cmd, show, engine, st) {
                engine.log(format!("Remote: {why}"));
            }
        }
        Command::Reset => {
            engine.reset_all(show);
            st.audition.stop_all();
            st.selected = engine.playhead;
            st.scroll_to_selected = true;
        }
        Command::GoCue(ref n)
        | Command::Select(ref n)
        | Command::Fire(ref n)
        | Command::Stop(ref n)
        | Command::FadeOut(ref n)
        | Command::LoadCue(ref n)
        | Command::PauseCue(ref n)
        | Command::ResumeCue(ref n)
        | Command::ResetCue(ref n)
        | Command::Devamp(ref n) => {
            let targets = remote_targets(show, st, engine, n);
            if targets.is_empty() {
                // Every cue playing is none at all if nothing is; a number
                // that names no cue is worth saying.
                if n != "active" {
                    engine.log(format!("Remote: there is no cue {}", remote_name(n)));
                }
                return;
            }
            for id in targets {
                match &cmd {
                    Command::GoCue(_) => {
                        // That cue, not the next slide of a slide show that is on.
                        select(show, st, engine, Some(id));
                        engine.go_playhead(show);
                        st.selected = engine.playhead;
                        st.scroll_to_selected = true;
                    }
                    Command::Select(_) => {
                        select(show, st, engine, Some(id));
                        st.scroll_to_selected = true;
                    }
                    Command::Fire(_) => engine.fire(show, id),
                    Command::Stop(_) => engine.stop_cue(id, 0.0),
                    Command::LoadCue(_) => {
                        engine.control_target(show, ControlAction::Load, id, "Remote");
                        select(show, st, engine, Some(id));
                        st.scroll_to_selected = true;
                    }
                    Command::PauseCue(_) => {
                        engine.control_target(show, ControlAction::Pause, id, "Remote")
                    }
                    Command::ResumeCue(_) => {
                        engine.control_target(show, ControlAction::Resume, id, "Remote")
                    }
                    Command::ResetCue(_) => {
                        engine.control_target(show, ControlAction::Reset, id, "Remote")
                    }
                    Command::Devamp(_) => {
                        engine.control_target(show, ControlAction::Devamp, id, "Remote")
                    }
                    _ => engine.fade_out_cue(show, id),
                }
            }
        }
    }
}

/// Arm, disarm or flag cues from a remote (OSC). These run the show, as
/// QLab lets a remote arm, and a stage manager flags during a run: they are
/// done in Show mode too (the owner's ruling), never while a test's show is in
/// place. Each is a step of its own to undo (`remote_step`). An error says
/// why nothing was done; a cue already as asked is no error.
pub fn remote_edit(
    cmd: &Command,
    show: &mut Show,
    engine: &mut Engine,
    st: &mut UiState,
) -> Result<(), String> {
    // Armed as asked (None: as it is); flagged as asked (None: as it is;
    // Some(None): turned over).
    let (n, arm, flag) = match cmd {
        Command::Arm(n) => (n, Some(true), None),
        Command::Disarm(n) => (n, Some(false), None),
        Command::Flag(n, to) => (n, None, Some(*to)),
        _ => return Err("not an edit".into()),
    };
    let targets = remote_targets(show, st, engine, n);
    if targets.is_empty() {
        // Every cue playing is none at all if nothing is.
        return if n == "active" {
            Ok(())
        } else {
            Err(format!("there is no cue {}", remote_name(n)))
        };
    }
    if st.test_locked {
        return Err(format!(
            "a test is running: stop it ({}) to change the show",
            TEST_MODE_ITEM.path()
        ));
    }
    let changes: Vec<(usize, bool, bool)> = targets
        .iter()
        .filter_map(|id| {
            let i = show.cue_index(*id)?;
            let c = &show.cues[i];
            let armed = arm.unwrap_or(c.armed);
            let flagged = flag.map_or(c.flagged, |to: Option<bool>| to.unwrap_or(!c.flagged));
            (c.armed != armed || c.flagged != flagged).then_some((i, armed, flagged))
        })
        .collect();
    if !changes.is_empty() {
        remote_step(show, st, |show| {
            for (i, armed, flagged) in changes {
                show.cues[i].armed = armed;
                show.cues[i].flagged = flagged;
            }
        });
    }
    Ok(())
}

/// Make `edit` to the show as a step of its own in the undo history: the
/// operator's edit under way (if any) is closed first, so the two never
/// merge, and the remote's is closed after, so the operator's next one
/// doesn't join it.
fn remote_step(show: &mut Show, st: &mut UiState, edit: impl FnOnce(&mut Show)) {
    if let Ok(before) = serde_json::to_string(show) {
        st.history.observe(&before, 0.0);
    }
    st.history.end_burst();
    edit(show);
    let after = serde_json::to_string(show).ok();
    if let Some(json) = &after {
        st.history.observe(json, 0.0);
    }
    st.history.end_burst();
    st.set_json(after);
    // Looked at again (QLab's updates, the network's show).
    st.json_stale = true;
}

/// How a remote message names a cue in a message to the log.
fn remote_name(n: &str) -> String {
    match n {
        "selected" | "playhead" | "active" => format!("“{n}”"),
        _ if n.starts_with('#') => format!("with the id {}", &n[1..]),
        _ => format!("numbered {n}"),
    }
}

/// The cues a remote message means by `n`: a cue number as written, `selected`
/// (the one selected in the list), `playhead` (the one the playhead is on),
/// `active` (every one that is playing), or `#<id>` (a cue's own id).
fn remote_targets(show: &Show, st: &UiState, engine: &Engine, n: &str) -> Vec<CueId> {
    let by_number = |n: &str| {
        show.cues
            .iter()
            .find(|c| c.number == n.trim())
            .map(|c| c.id)
    };
    match n {
        "selected" => st
            .selected
            .filter(|id| show.cue(*id).is_some())
            .into_iter()
            .collect(),
        "playhead" => engine
            .playhead
            .filter(|id| show.cue(*id).is_some())
            .into_iter()
            .collect(),
        "active" => {
            let mut ids: Vec<CueId> = engine.active.iter().map(|a| a.cue_id).collect();
            ids.dedup();
            ids.retain(|id| show.cue(*id).is_some());
            ids
        }
        _ => match n.strip_prefix('#').map(|id| id.trim().parse::<u64>()) {
            Some(Ok(id)) => show.cue(CueId(id)).map(|c| c.id).into_iter().collect(),
            Some(Err(_)) => Vec::new(),
            None => by_number(n).into_iter().collect(),
        },
    }
}

/// Make a new cue and put it where the selection says (see `Show::insert_slot`).
fn add_cue(
    show: &mut Show,
    st: &mut UiState,
    engine: &mut Engine,
    ty: CueType,
    file: Option<PathBuf>,
) {
    // On a timeline list: a clip at its playhead.
    if let Some(key) = timeline::list_tab::active(show, engine) {
        timeline::list_tab::add_clips(show, engine, st, key, vec![(ty, file)]);
        return;
    }
    let slot = show.insert_slot(st.selected, ty == CueType::Group, engine.active_list);
    let cue = show.make_cue(ty, file, slot.at);
    select_new(show, st, engine, slot.parent, cue.id);
    show.insert_cue(slot, cue);
}

/// What to look for by name: the missing files (`relink::missing_files`),
/// and the image sequences the check on its thread found a frame missing
/// from (by their first frames: no folder is listed here).
fn wanted_files(show: &Show, st: &UiState) -> Vec<PathBuf> {
    let mut v = relink::missing_files(show);
    v.extend(
        relink::missing_among(show, &st.missing)
            .into_iter()
            .map(|m| m.1),
    );
    v.sort();
    v.dedup();
    v
}

/// A new video cue of an image sequence (`media::sequence`): added as any
/// cue of a file is (on a timeline list, a clip at its playhead), then made
/// the sequence's, named after its frames.
fn add_sequence(
    show: &mut Show,
    st: &mut UiState,
    engine: &mut Engine,
    file: PathBuf,
    seq: crate::show::ImageSequence,
) {
    add_cue(show, st, engine, CueType::Video, Some(file.clone()));
    let added = st.selected.and_then(|id| show.cue_index(id));
    if let Some(c) = added.map(|i| &mut show.cues[i])
        && let Some(m) = c.kind.media_mut()
        && m.file == file
    {
        m.sequence = Some(seq);
        if let Some(p) = crate::media::sequence::pattern_of(&file) {
            c.name = p.shown();
        }
    }
}

/// Select a cue that was just added, opening its group so it can be seen.
fn select_new(
    show: &mut Show,
    st: &mut UiState,
    engine: &mut Engine,
    parent: Option<CueId>,
    id: CueId,
) {
    if let Some(CueKind::Group(g)) = parent
        .and_then(|p| show.cue_index(p))
        .map(|i| &mut show.cues[i].kind)
    {
        g.collapsed = false;
    }
    st.selected = Some(id);
    st.forget_multi();
    st.scroll_to_selected = true;
    if engine.playhead.is_none() {
        engine.playhead = Some(parent.unwrap_or(id));
    }
}

/// Selecting a cue puts the playhead on it, or on its group for a child.
fn select(show: &Show, st: &mut UiState, engine: &mut Engine, id: Option<CueId>) {
    // A cue in another list brings that list up.
    if let Some(c) = id.and_then(|id| show.cue(id)) {
        engine.switch_list(show, c.list);
    }
    st.selected = id;
    st.forget_multi();
    engine.playhead = id.map(|id| show.playhead_for(id));
}

fn set_show_mode(st: &mut UiState, engine: &mut Engine, on: bool) {
    st.show_mode = on;
    if on {
        // Nothing to paste in show mode.
        st.inspector.close_dialog();
    }
    st.confirm_edit_mode = false;
    st.capture_hotkey = None;
    engine.log(if on {
        "Show mode: the show can't be edited"
    } else {
        "Edit mode"
    });
    // Kept for this computer, so a restart in the middle of a show comes back protected.
    st.prefs.show_mode = on;
    if let Some(dir) = &st.layout_dir
        && let Err(e) = st.prefs.save(dir)
    {
        log::warn!("could not save the settings of this computer: {e}");
    }
}

fn apply(action: Action, show: &mut Show, engine: &mut Engine, st: &mut UiState) {
    st.sync_selection();
    if !matches!(
        action,
        Action::MenuOpened(_) | Action::Select(_) | Action::AuditionFromMenu(_)
    ) {
        st.menu_moved = None;
    }
    // While a test show is in place of the show, nothing may change it, save
    // it over the real one, or open another.
    if st.test_locked
        && (action.edits_the_show()
            || matches!(
                action,
                Action::Save
                    | Action::SaveAs
                    | Action::SaveShowTo(_)
                    | Action::ToggleShowMode
                    | Action::SetShowMode(_)
                    | Action::AskFile(..)
            ))
    {
        engine.log(format!(
            "A test is running: stop it ({}) to work on your show",
            TEST_MODE_ITEM.path()
        ));
        return;
    }
    if st.show_mode && action.edits_the_show() {
        engine.log("Show mode: switch to edit mode (Edit menu, or the button at the top right) to make changes");
        return;
    }
    let sel_idx = st.selected.and_then(|id| show.cue_index(id));
    match action {
        Action::Inspector(d) => inspector::apply(d, show, engine, st),
        // An audition's: it changes nothing of the show (`ui/audition.rs`).
        Action::MenuOpened(id) => {
            st.menu_moved = Some((id, st.selected, engine.playhead));
        }
        Action::AuditionFromMenu(id) => {
            // The right click selected the cue, and so moved the playhead:
            // put both back, as they were before the menu opened.
            // Only if they are still what the right click made them: a GO
            // while the menu was open moved the playhead on, and stays.
            if let Some((cue, selected, playhead)) = st.menu_moved.take()
                && cue == id
                && st.selected == Some(id)
                && engine.playhead == Some(show.playhead_for(id))
            {
                st.selected = selected;
                engine.playhead = playhead;
            }
            audition::apply(Action::AuditionCue(id), show, engine, st);
        }
        a @ (Action::AuditionCue(_)
        | Action::AuditionSelected
        | Action::AuditionFromHere
        | Action::AuditionStop(_)
        | Action::AuditionStopWaiting(_)
        | Action::AuditionStopAll
        | Action::ToggleAudition) => audition::apply(a, show, engine, st),
        Action::Timeline(a) => timeline::apply(a, show, engine, st),
        Action::Stage(e) => stage_edit::apply(e, show, engine, st),
        Action::PutScreen(screen, at) => {
            engine.put_screen(show, screen, at);
            st.screens_now = engine.moved_screens();
        }
        Action::Go => {
            if !st.go_guard.lets_through(show.go_guard_ms) {
                engine.log(format!(
                    "A second GO within {} ms was ignored ({})",
                    show.go_guard_ms,
                    settings::GO_GUARD.path()
                ));
                return;
            }
            // On a timeline list the playhead means nothing: what is picked stays.
            let on_timeline = timeline::list_tab::active(show, engine).is_some();
            engine.go(show);
            if !on_timeline {
                st.selected = engine.playhead;
                st.scroll_to_selected = true;
            }
        }
        Action::Space(hovered) => space_key(hovered, show, engine, st),
        Action::Remote(button) => remote_button(button, show, engine, st),
        Action::Panic => stop_everything(show, engine, st, HouseStop::Panic),
        Action::TogglePause => {
            let p = !engine.paused;
            engine.set_paused(p);
        }
        Action::Select(id) => {
            preview_edit::selected(st, id);
            select(show, st, engine, Some(id))
        }
        Action::SelectList(list) => {
            // Into a timeline list with the Timeline pane open (the panes):
            // its rows in the tab and its tracks in the pane, rather than the
            // tracks squeezed into the tab and the pane saying they are there.
            if list != engine.active_list
                && !st.prefs.new_layout
                && st.layout.is_open(Pane::Timeline)
                && timeline::list_tab::is_timeline_list(show, list)
            {
                st.timeline.list_rows = true;
            }
            let into_timeline =
                list != engine.active_list && timeline::list_tab::is_timeline_list(show, list);
            engine.switch_list(show, list);
            st.selected = engine.playhead;
            st.scroll_to_selected = true;
            // Where the editor is a workspace, a timeline list's tab opens it.
            if into_timeline && timeline::workspace::chosen(st) {
                let key = crate::timeline::TimelineKey::List(list);
                timeline::apply(timeline::TimelineAction::Open(Some(key)), show, engine, st);
            }
        }
        Action::AddList => {
            let n = show.lists.len() + 2;
            let id = show.add_list(&format!("List {n}"));
            engine.switch_list(show, id);
            st.selected = None;
        }
        Action::RenameList(id, name) => {
            if id == 0 {
                show.main_list_name = (!name.trim().is_empty()).then_some(name);
            } else if let Some(l) = show.lists.iter_mut().find(|l| l.id == id) {
                l.name = name;
            }
        }
        Action::RemoveList(id) => {
            for cue in show.remove_list(id) {
                engine.stop_cue(cue, 0.0);
            }
            engine.sync_lists(show);
            if st.selected.is_some_and(|id| show.cue(id).is_none()) {
                st.selected = engine.playhead;
            }
        }
        Action::MoveToList(id, list)
            if show
                .cue(show.top_id(id))
                .is_some_and(|c| timeline::list_tab::refuses(show, list, c)) =>
        {
            engine.log(timeline::list_tab::NO_GROUPS);
        }
        Action::MoveToList(id, list) => {
            let top = show.top_id(id);
            if let Some(i) = show.cue_index(id)
                && show.move_to_list(i, list).is_some()
            {
                // Into a timeline list: at its playhead (not at its old pre-wait).
                let key = TimelineKey::List(list);
                if timeline::list_tab::is_timeline_list(show, list) {
                    let at = engine.timeline(show, key).pos;
                    crate::timeline::edit::place_at(show, key, &[top], at);
                }
                // Where it was is no longer where the playhead can be.
                if engine
                    .playhead
                    .is_some_and(|p| show.cue(p).is_some_and(|c| c.list != engine.active_list))
                {
                    engine.playhead = None;
                }
                st.selected = engine.playhead;
            }
        }
        Action::GoList(n) => {
            let ids = show.list_ids();
            if let Some(&list) = ids.get((n as usize).saturating_sub(1)) {
                engine.go_list(show, list);
            }
        }
        Action::SetColor(id, color) => {
            if let Some(i) = show.cue_index(id) {
                show.cues[i].color = color;
            }
        }
        Action::Renumber => {
            let n = show.renumber();
            engine.log(format!("Renumbered the cues ({n} changed)"));
        }
        // Into show mode at once; out of it only once it is confirmed.
        Action::ToggleShowMode => {
            if st.show_mode {
                st.confirm_edit_mode = true;
            } else {
                set_show_mode(st, engine, true);
            }
        }
        Action::SetShowMode(on) => set_show_mode(st, engine, on),
        Action::FocusFind => st.find_focus = true,
        Action::SelectRelative(d) => {
            if show.cues.is_empty() {
                return;
            }
            let i = match sel_idx {
                Some(i) => show.step_visible(i, d).unwrap_or(i),
                None => 0,
            };
            let id = show.cues[i].id;
            select(show, st, engine, Some(id));
            st.scroll_to_selected = true;
        }
        Action::AddCue(ty) => match ty {
            // A cue made from a file: ask which, and add it when it is chosen.
            CueType::Video | CueType::Image | CueType::Audio => {
                start_dialog(st, show, DialogFor::AddCue(ty));
            }
            _ => add_cue(show, st, engine, ty, None),
        },
        Action::AddCueFile(ty, file) => {
            // A picture that is a frame of a sequence (as the dialog's thread
            // found): asked first.
            match sequence_ui::take_offer(&st.seq_offer, &file) {
                Some(Some(found)) if matches!(ty, CueType::Image | CueType::Video) => {
                    st.seq_question = Some(sequence_ui::SeqQuestion {
                        picked: file,
                        ty,
                        found,
                    });
                }
                _ => add_cue(show, st, engine, ty, Some(file)),
            }
        }
        Action::AddCueFileAsIs(ty, file) => add_cue(show, st, engine, ty, Some(file)),
        Action::AddSequence(file, seq) => add_sequence(show, st, engine, file, seq),
        Action::AddSequenceFrom(picked) => {
            // As the dialog's thread found it (no folder is read here).
            let found = sequence_ui::take_offer(&st.seq_offer, &picked).flatten();
            match found {
                Some(f) => {
                    if let Some(gaps) = f.gap_words() {
                        engine.log(format!("{}: {gaps}", f.pattern.shown()));
                    }
                    let seq = f.sequence(sequence_ui::new_rate());
                    add_sequence(show, st, engine, f.file.clone(), seq);
                }
                None => engine.problem(format!(
                    "No numbered pictures were found {} {} (an image sequence is two or more \
                     pictures named alike, numbered in a row: shot_0001.png, shot_0002.png…).",
                    if picked.is_dir() { "in" } else { "beside" },
                    picked.display()
                )),
            }
        }
        Action::AskFile(purpose) => start_dialog(st, show, purpose),
        // A slide show is a group: not on a timeline list.
        Action::AskSlides(None) | Action::AskDeck(None)
            if timeline::list_tab::active(show, engine).is_some() =>
        {
            engine.log(timeline::list_tab::NO_GROUPS);
        }
        Action::AskSlides(group) => start_slide_dialog(st, group),
        Action::AskDeck(group) => start_deck_dialog(st, engine.active_list, group),
        Action::ImportSlides(group, (anchor, list), name, slides, advance) => {
            let gid = match group {
                Some(g) => g,
                None => {
                    let slot = show.insert_slot(anchor, true, list);
                    // (A slide show is a structure: no group template.)
                    let mut cue = show.plain_cue(CueType::Group, None, slot.at);
                    cue.name = name;
                    if let CueKind::Group(g) = &mut cue.kind {
                        g.slides = Some(SlideShow {
                            advance,
                            ..SlideShow::default()
                        });
                    }
                    let gid = cue.id;
                    show.insert_cue(slot, cue);
                    gid
                }
            };
            show.add_slides_timed(gid, slides);
            select_new(show, st, engine, None, gid);
        }
        Action::AddSlides(Some(group), files) => show.add_slides(group, files),
        Action::AddSlides(None, mut files) => {
            files.sort();
            let slot = show.insert_slot(st.selected, true, engine.active_list);
            let mut cue = show.plain_cue(CueType::Group, None, slot.at);
            cue.name = "Slide show".into();
            if let CueKind::Group(g) = &mut cue.kind {
                g.slides = Some(SlideShow::default());
            }
            let gid = cue.id;
            show.insert_cue(slot, cue);
            show.add_slides(gid, files);
            select_new(show, st, engine, None, gid);
        }
        Action::SetSlide(id, field, value) => {
            if let Some(i) = show.cue_index(id)
                && let CueKind::Image(m) = &mut show.cues[i].kind
            {
                match field {
                    SlideField::Fade => m.slide_fade = value,
                    SlideField::Duration => m.slide_duration = value,
                }
                show.relay_slides();
            }
        }
        Action::MoveSlide(id, d) => {
            if let Some(i) = show.cue_index(id)
                && let Some(p) = show.cues[i].parent
            {
                let target = i as i32 + d;
                let inside = target >= 0
                    && (target as usize) < show.cues.len()
                    && show.cues[target as usize].parent == Some(p);
                if inside {
                    show.cues.swap(i, target as usize);
                    show.relay_slides();
                }
            }
        }
        Action::RemoveSlide(id) => {
            if let Some(i) = show.cue_index(id) {
                for gone in show.delete(i) {
                    engine.stop_cue(gone, 0.0);
                }
                if st.selected == Some(id) {
                    st.selected = None;
                }
                show.relay_slides();
            }
        }
        Action::ConvertToHap(id, kind) => {
            let file = show
                .cue(id)
                .and_then(|c| c.kind.media())
                .map(|m| m.file.clone());
            match (file, engine.ff.clone()) {
                (Some(file), Some(ff)) if !st.conversions.iter().any(|(c, _)| *c == id) => {
                    engine.log(format!("Converting {} to Hap…", file.display()));
                    let (tx, rx) = std::sync::mpsc::channel();
                    let started = std::thread::Builder::new()
                        .name("hap-convert".into())
                        .spawn(move || {
                            let _ = tx.send(
                                crate::media::convert::to_hap(&ff, &file, kind)
                                    .map_err(|e| format!("{e:#}")),
                            );
                        });
                    match started {
                        Ok(_) => st.conversions.push((id, rx)),
                        Err(e) => engine.log(format!("Couldn't start the conversion: {e}")),
                    }
                }
                (Some(_), Some(_)) => engine.log("That video is already being converted"),
                (_, None) => engine.log("ffmpeg wasn't found, so nothing can be converted"),
                _ => {}
            }
        }
        Action::SetRecordFolder(id, folder) => {
            if let Some(crate::show::StreamOut {
                kind: crate::show::StreamKind::Record { folder: f, .. },
                ..
            }) = show
                .outputs
                .iter_mut()
                .find(|o| o.id == id)
                .and_then(|o| o.stream.as_mut())
            {
                *f = folder.to_string_lossy().into_owned();
            }
        }
        Action::SetCueFile(id, file) => {
            if let Some(i) = show.cue_index(id)
                && let Some(m) = show.cues[i].kind.media_mut()
            {
                engine.probe.invalidate(&file);
                engine.waveforms.invalidate(&file);
                st.cue_media.forget(&file);
                // An image sequence's cue given a frame of another: that
                // sequence (its rate kept), as the dialog's thread found it,
                // else as the frame's name says (no folder is read here);
                // given a file that isn't numbered, it is no sequence any more.
                let offer = sequence_ui::take_offer(&st.seq_offer, &file).flatten();
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
                let file = match m.sequence.as_mut() {
                    Some(seq) => match (
                        offer,
                        name.as_deref()
                            .and_then(crate::media::sequence::pattern_of_name),
                    ) {
                        (Some(f), _) => {
                            seq.start = f.start;
                            seq.count = f.count;
                            f.file
                        }
                        (None, Some(p)) if crate::media::sequence::is_still(&file) => {
                            file.with_file_name(p.name())
                        }
                        _ => {
                            m.sequence = None;
                            file
                        }
                    },
                    None => file,
                };
                m.file = file;
                // A text's family was one of its old file's (or this
                // computer's): kept only if the new file has it.
                if let CueKind::Text(t) = &mut show.cues[i].kind
                    && !crate::fonts::keeps_family(&t.font.family, &t.media.file)
                {
                    t.font.family.clear();
                }
            }
        }
        Action::AddFiles(files) => {
            // On a timeline list's tab: clips at its playhead, one after another.
            if let Some(key) = timeline::list_tab::active(show, engine)
                && !files
                    .iter()
                    .any(|f| f.extension().is_some_and(|e| e == SHOW_EXTENSION))
            {
                let mut cues = Vec::new();
                for f in files {
                    match guess_cue_type(&f) {
                        Some(ty) => cues.push((ty, Some(f))),
                        None => engine.log(format!("Unsupported file type: {}", f.display())),
                    }
                }
                timeline::list_tab::add_clips(show, engine, st, key, cues);
                return;
            }
            for f in files {
                if f.extension().is_some_and(|e| e == SHOW_EXTENSION) {
                    leave::ask(leave::Leave::OpenFile(f), show, engine, st);
                    return;
                }
                match guess_cue_type(&f) {
                    Some(ty) => add_cue(show, st, engine, ty, Some(f)),
                    None => engine.log(format!("Unsupported file type: {}", f.display())),
                }
            }
        }
        Action::Delete => {
            let picked = st.selection(show);
            // A group goes with its children.
            if let Some((i, removed)) = show.delete_many(&picked) {
                for id in &removed {
                    engine.stop_cue(*id, 0.0);
                }
                let next = show
                    .cues
                    .get(i.min(show.cues.len().saturating_sub(1)))
                    .map(|c| c.id);
                if engine.playhead.is_some_and(|p| removed.contains(&p)) {
                    engine.playhead = next.map(|id| show.playhead_for(id));
                }
                st.selected = next;
                st.forget_multi();
            }
        }
        Action::Copy => {
            let picked = st.selection(show);
            let copied = show.copy_cues(&picked);
            if !copied.is_empty() {
                let n = picked.len();
                st.clipboard = copied;
                st.clipboard_epoch = st.show_epoch;
                st.clipboard_cut = false;
                engine.log(if n == 1 {
                    "Copied the cue".to_string()
                } else {
                    format!("Copied {n} cues")
                });
            }
        }
        Action::Cut => {
            apply(Action::Copy, show, engine, st);
            // What was cut comes back with its ids, so what aimed at it still does.
            let kept = !st.clipboard.is_empty();
            apply(Action::Delete, show, engine, st);
            st.clipboard_cut = kept;
        }
        Action::Paste
            if timeline::list_tab::active(show, engine).is_some()
                && st
                    .clipboard
                    .iter()
                    .any(|c| matches!(c.kind, CueKind::Group(_))) =>
        {
            engine.log(timeline::list_tab::NO_GROUPS);
        }
        // Onto the timeline list being worked: at its playhead, on their tracks.
        Action::Paste if let Some(key) = timeline::list_tab::active(show, engine) => {
            let at = engine.timeline(show, key).pos;
            timeline::paste_into(show, engine, st, key, at);
        }
        Action::Paste => {
            let copies = std::mem::take(&mut st.clipboard);
            let heads = show.paste_cues(
                &copies,
                st.selected,
                engine.active_list,
                st.clipboard_epoch == st.show_epoch,
                st.clipboard_cut,
            );
            st.clipboard = copies;
            // Only the first paste of a cut puts the cues back as they were.
            st.clipboard_cut = false;
            if let Some(&last) = heads.last() {
                // The new cues are the selection, and a group they went into is opened.
                let parent = show.cue(last).and_then(|c| c.parent);
                select_new(show, st, engine, parent, last);
                if heads.len() > 1 {
                    st.select_many(heads.clone(), last);
                }
                engine.log(if heads.len() == 1 {
                    "Pasted the cue".to_string()
                } else {
                    format!("Pasted {} cues", heads.len())
                });
            }
        }
        Action::Duplicate => {
            let picked = st.selection(show);
            // A group's copy has its children; they aren't copied again.
            let lead: Vec<CueId> = picked
                .iter()
                .copied()
                .filter(|&id| {
                    show.cue(id)
                        .and_then(|c| c.parent)
                        .is_none_or(|g| !picked.contains(&g))
                })
                .collect();
            let mut copies = Vec::new();
            let mut parent = None;
            for id in lead {
                if let Some(i) = show.cue_index(id) {
                    parent = show.cues[i].parent;
                    copies.push(show.duplicate(i));
                }
            }
            match copies.as_slice() {
                [] => {}
                [one] => select_new(show, st, engine, parent, *one),
                [.., last] => {
                    let last = *last;
                    select_new(show, st, engine, parent, last);
                    st.select_many(copies, last);
                }
            }
        }
        Action::Move(d) => {
            let picked = st.selection(show);
            // A group carries its children, so they don't move separately.
            let mut lead: Vec<CueId> = picked
                .iter()
                .copied()
                .filter(|&id| {
                    show.cue(id)
                        .and_then(|c| c.parent)
                        .is_none_or(|g| !picked.contains(&g))
                })
                .collect();
            if d > 0 {
                lead.reverse();
            }
            let mut moved = false;
            for id in lead {
                let Some(i) = show.cue_index(id) else {
                    continue;
                };
                // The first that can't move holds the rest back.
                if show.move_cue(i, d).is_none() {
                    break;
                }
                moved = true;
            }
            if moved {
                // A child that left its group moves the playhead's idea of its home.
                if let Some(s) = st.selected {
                    engine.playhead = Some(show.playhead_for(s));
                }
                st.scroll_to_selected = true;
            }
        }
        Action::ToggleSelect(id) => {
            let mut now = st.selection(show);
            match now.iter().position(|&x| x == id) {
                Some(p) => {
                    now.remove(p);
                }
                None => now.push(id),
            }
            match now.last().copied() {
                None => {
                    st.selected = None;
                    st.forget_multi();
                }
                Some(primary) => st.select_many(now, primary),
            }
        }
        Action::SelectRange(id) => {
            let anchor = st.selected.unwrap_or(id);
            let mut rows = show.visible_indices();
            rows.retain(|&i| show.cues[i].list == engine.active_list);
            let at = |id| rows.iter().position(|&i| show.cues[i].id == id);
            if let (Some(a), Some(b)) = (at(anchor), at(id)) {
                let (lo, hi) = (a.min(b), a.max(b));
                let ids = rows[lo..=hi].iter().map(|&i| show.cues[i].id).collect();
                st.select_many(ids, id);
            } else {
                select(show, st, engine, Some(id));
            }
        }
        Action::MoveCues(ids, at) => {
            if show.move_cues(&ids, at) {
                if let DropAt::Into(g) = at
                    && let Some(i) = show.cue_index(g)
                    && let CueKind::Group(g) = &mut show.cues[i].kind
                {
                    g.collapsed = false;
                }
                // A cue that went into or out of a group changes the playhead's top-level cue.
                engine.playhead = engine.playhead.map(|p| show.playhead_for(p));
                let primary = st
                    .selected
                    .filter(|s| ids.contains(s))
                    .or_else(|| ids.last().copied());
                if let Some(primary) = primary {
                    st.select_many(ids, primary);
                }
                st.scroll_to_selected = true;
            }
        }
        Action::New => leave::ask(leave::Leave::New, show, engine, st),
        Action::Open => leave::ask(leave::Leave::Open, show, engine, st),
        Action::OpenShowFile(path, changed) => {
            // Edited while the dialog was open: ask again before they are lost.
            if changed {
                leave::ask(leave::Leave::OpenFile(path), show, engine, st);
            } else {
                match Show::load(&path) {
                    Ok(new) => load_into(new, Some(path), show, engine, st),
                    Err(e) => engine.log(format!("Could not open show: {e:#}")),
                }
            }
        }
        // (Not over a file a newer NewQ saved: `newer_file`.)
        Action::Save => match newer_file::save_target(st) {
            Some(path) => start_save(show, engine, st, path),
            None => start_dialog(st, show, DialogFor::SaveShow),
        },
        Action::SaveAs => start_dialog(st, show, DialogFor::SaveShow),
        Action::SaveShowTo(path) => start_save(show, engine, st, path),
        Action::FireSelected => {
            if let Some(id) = st.selected {
                engine.fire(show, id);
            }
        }
        Action::Undo => {
            if let Some(json) = st.history.undo() {
                restore(&json, show, engine, st);
            }
        }
        Action::Redo => {
            if let Some(json) = st.history.redo() {
                restore(&json, show, engine, st);
            }
        }
        Action::FireCue(id) => engine.fire(show, id),
        Action::StopCue(id) => engine.stop_cue(id, 0.0),
        Action::FadeOutCue(id) => engine.fade_out_cue(show, id),
        Action::TogglePane(pane) => {
            if pane == Pane::Settings {
                if st.settings_open() {
                    close_settings(st);
                } else {
                    st.layout.open(pane);
                }
            } else {
                st.layout.toggle(pane);
            }
        }
        Action::ToggleOverrides => {
            let opening = !st.layout.is_open(Pane::Overrides);
            st.layout.toggle(Pane::Overrides);
            // The new interface draws it beside the Operator view's GO.
            if opening
                && st.prefs.new_layout
                && !st.layout.is_popped_out(Pane::Overrides)
                && (st.modern_view != modern::View::Operator || st.settings_open())
            {
                apply(Action::ShowView(modern::View::Operator), show, engine, st);
            }
        }
        Action::NewPreview => {
            let windowed = st.prefs.new_layout || timeline::workspace::replaces_panes(st);
            let made = if windowed {
                st.layout.new_preview_window()
            } else {
                st.layout.new_preview()
            };
            if made.is_none() {
                log::warn!("no more previews can be opened");
            }
            st.note_preview_panes();
        }
        Action::PopOut(pane) => st.layout.pop_out(pane),
        Action::DockBack(pane) => st.layout.dock_back(pane),
        Action::ResetLayout => st.layout.reset(),
        Action::ToggleMedia => st.show_media = !st.show_media,
        Action::OpenSettings(page) => {
            st.layout.open(Pane::Settings);
            st.settings_page = page;
        }
        Action::CloseSettings => close_settings(st),
        Action::Net(a) => st.net_requests.push(a),
        Action::MediaTo(to, msg) => st.media_requests.push((to, msg)),
        Action::PlaySoundHere(id, old) => {
            let me = st.net.me.id;
            if let Some(o) = show.audio_outputs.iter_mut().find(|o| o.id == id) {
                o.move_to(old, me);
                engine.log(format!(
                    "Sound output {} plays on this computer now",
                    o.name
                ));
            }
        }
        Action::AddLibraryFolder(dir) => {
            if !show.library_folders.contains(&dir) {
                show.library_folders.push(dir);
            }
        }
        Action::SetNewLayout(on) => {
            st.prefs.new_layout = on;
            // An open timeline workspace stays open in the other interface.
            if on && st.timeline.open && timeline::workspace::chosen(st) {
                st.modern_view = modern::View::Timeline;
            } else if st.modern_view == modern::View::Timeline {
                st.modern_view = modern::View::Editor;
            }
            if let Some(dir) = &st.layout_dir
                && let Err(e) = st.prefs.save(dir)
            {
                log::warn!("could not save the settings of this computer: {e}");
            }
        }
        Action::ShowView(v) => modern::show_view(v, show, engine, st),
        Action::ToggleSettings => {
            if st.settings_open() {
                close_settings(st);
            } else {
                st.layout.open(Pane::Settings);
            }
        }
        Action::ToggleAbout => st.show_about = !st.show_about,
        Action::ToggleKeys => st.show_keys = !st.show_keys,
        Action::OpenLogFolder => {
            if let Err(e) = crate::testmode::session::open_folder(&crate::crash::log_dir()) {
                engine.problem(format!("Couldn't open the log folder: {e}"));
            }
        }
        Action::ToggleTestMode => {
            st.test.open = !st.test.open;
            // Opened: the test last chosen on this computer is chosen again.
            if st.test.open {
                st.test.choose_pick(st.prefs.test_pick);
            }
        }
        Action::ToggleStats => st.stats_open = !st.stats_open,
        Action::MakeSyncClip => match engine.ff.clone() {
            None => st.sync_note = "ffmpeg wasn't found, so there's no clip to make.".into(),
            Some(ff) => {
                st.sync_note.clear();
                let path = crate::crash::log_dir().join("newq-sync-test.mp4");
                let (tx, rx) = std::sync::mpsc::channel();
                let started =
                    std::thread::Builder::new()
                        .name("sync-clip".into())
                        .spawn(move || {
                            let made = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                                .map_err(|e| e.to_string())
                                .and_then(|_| {
                                    ff.make_sync_clip(&path).map_err(|e| format!("{e:#}"))
                                });
                            let _ = tx.send(made.map(|_| path));
                        });
                match started {
                    Ok(_) => st.sync_clip = Some(rx),
                    Err(e) => st.sync_note = format!("Couldn't start: {e}"),
                }
            }
        },
        Action::AddSyncCue(path) => {
            add_cue(show, st, engine, CueType::Video, Some(path));
            let new = st.selected.and_then(|id| show.cue_index(id));
            if let Some(c) = new.map(|i| &mut show.cues[i]) {
                c.name = "Sync test".into();
                if let Some(m) = c.kind.media_mut() {
                    m.loop_media = true;
                }
            }
        }
        Action::ExportCueSheet(path) => match crate::export::write(&path, show, engine) {
            Ok(n) => engine.log(format!(
                "Exported {n} cue{} to {}",
                if n == 1 { "" } else { "s" },
                path.display()
            )),
            Err(e) => engine.log(format!("Could not export the cue sheet: {e}")),
        },
        Action::RelinkFolder(root) => {
            // On its own thread: a big folder takes a while to read, and the
            // show must not freeze meanwhile. One search at a time.
            if st.folder_search.is_none() {
                let wanted = wanted_files(show, st);
                st.media_note = String::new();
                st.folder_search = Some(relink::FolderSearch::start(
                    root,
                    wanted,
                    relink::SEARCH_BUDGET,
                ));
            }
        }
        Action::FindOnComputer => {
            let names: std::collections::HashSet<std::ffi::OsString> = wanted_files(show, st)
                .iter()
                .filter_map(|p| p.file_name().map(|n| n.to_os_string()))
                .collect();
            if !names.is_empty() {
                let show_dir = st.show_path.as_deref().and_then(|p| p.parent());
                let roots = relink::default_roots(show_dir);
                st.media_note = String::new();
                st.search = Some(relink::Search::start(roots, names, relink::SEARCH_BUDGET));
            }
        }
        Action::RelinkMany(pairs) => {
            let moved: HashMap<PathBuf, PathBuf> = pairs.into_iter().collect();
            let linked = relink::relink(show, &moved);
            st.media_note = format!("Linked {} to the suggested files.", linked.words());
        }
        Action::RelinkVenue(new) => {
            if let Some(old) = relink::venue_model(show).map(Path::to_path_buf)
                && relink::apply_venue(show, &HashMap::from([(old, new.clone())]))
            {
                st.media_note = format!("Linked the venue model to {}.", new.display());
            }
        }
        Action::RelinkMask(old, new) => {
            let (n, t) = relink::apply_masks(show, &HashMap::from([(old, new.clone())]));
            if n + t > 0 {
                st.media_note = format!(
                    "Linked {} to {}.",
                    relink::Linked {
                        masks: n,
                        templates: t,
                        ..Default::default()
                    }
                    .words(),
                    new.display()
                );
            }
        }
        Action::RelinkVariant(old, new) => {
            let n = relink::apply_variants(show, &HashMap::from([(old, new.clone())]));
            if n > 0 {
                st.media_note = format!(
                    "Linked {} to {}.",
                    relink::Linked {
                        variants: n,
                        ..Default::default()
                    }
                    .words(),
                    new.display()
                );
            }
        }
        Action::SetVariantFile(id, choice, file) => {
            if let Some(v) = show
                .cues
                .iter_mut()
                .find(|c| c.id == id)
                .and_then(|c| c.variants.as_mut())
            {
                v.files.insert(choice, file);
            }
        }
        Action::ChooseVariant(set, choice) => variants_ui::switch(show, engine, st, set, choice),
        Action::SetMaskFile(id, file) => {
            if let Some(c) = show
                .cues
                .iter_mut()
                .chain(show.templates.iter_mut())
                .find(|c| c.id == id)
                && let Some(m) = c.kind.media_mut()
            {
                let keep = m.mask.picture.take();
                m.mask.picture = Some(crate::show::MaskPicture {
                    from: crate::show::MaskFrom::File(file),
                    ..keep.unwrap_or_else(|| crate::show::MaskPicture::file(PathBuf::new()))
                });
            }
        }
        Action::RelinkMpcdi(old, new) => {
            let n = relink::apply_mpcdi(show, &HashMap::from([(old, new.clone())]));
            if n > 0 {
                st.media_note = format!(
                    "Linked {} to {}.",
                    relink::Linked {
                        displays: n,
                        ..Default::default()
                    }
                    .words(),
                    new.display()
                );
            }
        }
        Action::UseMpcdi(id, path) => {
            st.mpcdi.refused.remove(&id);
            if let Err(e) = mpcdi_ui::start_import(st, id, path) {
                engine.problem(format!("The MPCDI file wasn't read: {e}"));
            }
        }
        Action::SetMpcdi(id, m) => {
            st.mpcdi.refused.remove(&id);
            if let Some(o) = show.outputs.iter_mut().find(|o| o.id == id) {
                o.mpcdi = m;
            }
        }
        Action::MpcdiRefused(id, why) => {
            engine.problem(why.clone());
            st.mpcdi.refused.insert(id, why);
        }
        Action::RelinkScreenModel(old, new) => {
            let n = relink::apply_screens(show, &HashMap::from([(old, new.clone())]));
            if n > 0 {
                st.media_note = format!(
                    "Linked {} to {}.",
                    relink::linked_words(0, false, n),
                    new.display()
                );
            }
        }
        Action::RelinkCue(id, new) => {
            let old = show
                .cue(id)
                .and_then(|c| c.kind.linked_media())
                .map(|m| m.file.clone());
            if let Some(old) = old {
                // A sequence's new frame: what the dialog's thread found
                // beside it (no folder is read here).
                let found: HashMap<PathBuf, crate::media::sequence::Found> =
                    sequence_ui::take_offer(&st.seq_offer, &new)
                        .flatten()
                        .map(|f| (new.clone(), f))
                        .into_iter()
                        .collect();
                let n = relink::apply_found(show, &HashMap::from([(old, new.clone())]), &found);
                st.media_note = format!(
                    "Linked {n} cue{} to {}.",
                    if n == 1 { "" } else { "s" },
                    new.display()
                );
                engine.probe.invalidate(&new);
                st.cue_media.forget(&new);
            }
        }
        Action::CollectMedia(dest) => {
            if st.collect_job.is_none() {
                // The cues' and templates' files and the displays' MPCDI files.
                let files = relink::collect_files(show);
                // Image sequences go whole, each into a folder of its own.
                let seqs = crate::net::store::manifest::sequences(show);
                // The venue model and the model screens' models go too, each
                // with what it reads beside it.
                let mut models: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
                if let Some(venue) = relink::venue_model(show).map(Path::to_path_buf) {
                    let side = relink::venue_files(show, &st.venue_side)
                        .into_iter()
                        .skip(1)
                        .collect();
                    models.push((venue, side));
                }
                for m in relink::screen_models(show, &st.screen_sides) {
                    models.push((m.files[0].clone(), m.files[1..].to_vec()));
                }
                let progress = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let (tx, done) = std::sync::mpsc::channel();
                let total = files.len()
                    + models.iter().map(|(_, s)| 1 + s.len()).sum::<usize>()
                    + seqs
                        .iter()
                        .map(|(_, s)| s.safe().count as usize)
                        .sum::<usize>();
                let (p, d) = (progress.clone(), dest.clone());
                let _ = std::thread::Builder::new()
                    .name("collect-media".into())
                    .spawn(move || {
                        let mut out = relink::collect_with_models(&d, &files, &models, &p);
                        relink::collect_sequences(&mut out, &d, &seqs, &p);
                        let _ = tx.send(out);
                    });
                st.collect_job = Some(CollectJob {
                    done,
                    progress,
                    total,
                    dest,
                });
            }
        }
        Action::CaptureHotkey(id) => st.capture_hotkey = id,
        Action::SetHotkey(id, key) => {
            show.set_hotkey(id, key);
            st.capture_hotkey = None;
        }
        Action::SetMidiNote(id, note) => show.set_midi_note(id, note),
        Action::SetPreWait(id, t) => {
            if let Some(c) = show.cues.iter_mut().find(|c| c.id == id) {
                c.pre_wait = if t.is_finite() { t.max(0.0) } else { 0.0 };
            }
        }
        Action::StopSelected => {
            if let Some(id) = st.selected {
                engine.stop_cue(id, 0.0);
            }
        }
        Action::StopInstance(i, fade) => engine.stop_instance(i, fade),
        Action::FadeOutInstance(i) => engine.fade_out_instance(show, i),
        Action::Seek(i, to) => {
            if let Err(e) = engine.seek(show, i, to) {
                engine.log(format!("Can't scrub: {e}"));
            }
        }
        Action::EditGeometry(id) => {
            // A mapped projector's fine-tune left flat is no fine-tune:
            // nothing is written for it.
            if let Some(was) = st.geometry_edit.filter(|w| Some(*w) != id)
                && let Some(fine) = fine_tune_of(show, was)
                && fine.as_ref().is_some_and(|m| m.is_flat())
            {
                *fine = None;
            }
            st.geometry_edit = id;
            st.handle_sel.set(None);
        }
        Action::EditArea(id) => {
            st.area_edit = id;
            st.handle_sel.set(None);
        }
        Action::NudgePicture(d) => preview_edit::nudge(show, st, d),
        Action::Nudge(d) => {
            if let Some(sel) = st.selected_handle() {
                if let Quad::Mesh(id) = sel.quad {
                    let size = st
                        .previews
                        .iter()
                        .find(|p| p.id == id)
                        .map_or((1920, 1080), |p| p.canvas);
                    let mesh = match fine_tune_of(show, id) {
                        Some(fine) => fine.as_mut(),
                        None => show
                            .outputs
                            .iter_mut()
                            .find(|o| o.id == id)
                            .and_then(|o| o.mesh.as_mut()),
                    };
                    if let Some(mesh) = mesh
                        && let Some(point) = sel.corner.and_then(|k| mesh.points.get_mut(k))
                    {
                        nudge_point(point, d, size, sel.quad.range());
                    }
                } else {
                    let target = match sel.quad {
                        Quad::Pin(id) => {
                            let size = st
                                .previews
                                .iter()
                                .find(|p| p.id == id)
                                .map_or((1920, 1080), |p| p.canvas);
                            show.outputs
                                .iter_mut()
                                .find(|o| o.id == id)
                                .map(|o| (&mut o.corners, size))
                        }
                        Quad::Area(id) => {
                            let size = sub_display_size(st, id);
                            show.outputs
                                .iter_mut()
                                .find(|v| v.id == id)
                                .map(|v| (&mut v.area, size))
                        }
                        Quad::Mesh(_) => None,
                    };
                    if let Some((corners, size)) = target {
                        nudge(corners, sel.corner, d, size, sel.quad.range());
                    }
                }
            }
        }
        Action::AddSubDisplay(display) => {
            st.area_edit = Some(show.add_sub_display(display));
            st.handle_sel.set(None);
        }
        Action::FadeOutSelected => {
            if let Some(id) = st.selected {
                engine.fade_out_cue(show, id);
            }
        }
        Action::SetTransition(id, t) => {
            if let Some(i) = show.cue_index(id)
                && let Some(m) = show.cues[i].kind.media_mut()
            {
                m.transition = t;
                if t.uses_time() && m.fade_in <= 0.0 {
                    m.fade_in = 1.0;
                }
            }
        }
        Action::SetArmed(id, armed) => {
            if let Some(i) = show.cue_index(id) {
                show.cues[i].armed = armed;
            }
        }
        Action::SetFlagged(id, flagged) => {
            if let Some(i) = show.cue_index(id) {
                show.cues[i].flagged = flagged;
            }
        }
        Action::ToggleFlagged => {
            // All the picked cues take the opposite of the first's state.
            if let Some(i) = sel_idx {
                let flagged = !show.cues[i].flagged;
                for id in st.selection(show) {
                    if let Some(k) = show.cue_index(id) {
                        show.cues[k].flagged = flagged;
                    }
                }
            }
        }
        Action::NextFlagged => {
            match show.next_flagged(st.selected, engine.active_list) {
                Some(id) => {
                    // A child folded away in its group is shown: unfolded, as
                    // its arrow does (`ToggleGroup`: saved, a step to undo).
                    if let Some(g) = show.cue(id).and_then(|c| c.parent)
                        && let Some(gi) = show.cue_index(g)
                        && let CueKind::Group(gc) = &mut show.cues[gi].kind
                    {
                        gc.collapsed = false;
                    }
                    select(show, st, engine, Some(id));
                    st.scroll_to_selected = true;
                }
                None => engine.log(
                    if show
                        .cues
                        .iter()
                        .any(|c| c.flagged && c.list == engine.active_list)
                    {
                        "No other cue in this list is flagged"
                    } else {
                        "No cue in this list is flagged"
                    }
                    .to_string(),
                ),
            }
        }
        Action::ClearFlags => {
            let n = show.clear_flags();
            engine.log(format!(
                "Took the flag off {n} cue{}",
                if n == 1 { "" } else { "s" }
            ));
        }
        Action::ClearPlayed => engine.clear_played(),
        Action::ToggleArmed => {
            // All the picked cues take the opposite of the first's state.
            if let Some(i) = sel_idx {
                let armed = !show.cues[i].armed;
                for id in st.selection(show) {
                    if let Some(k) = show.cue_index(id) {
                        show.cues[k].armed = armed;
                    }
                }
            }
        }
        Action::ToggleGroup(id) => {
            if let Some(i) = show.cue_index(id)
                && let CueKind::Group(g) = &mut show.cues[i].kind
            {
                g.collapsed = !g.collapsed;
                // Don't leave the selection on a cue that just disappeared. (The
                // playhead stays: on a child of a "start first and enter"
                // group, the group's row shows it.)
                if g.collapsed
                    && st
                        .selected
                        .and_then(|s| show.cue(s))
                        .is_some_and(|c| c.parent == Some(id))
                {
                    st.selected = Some(id);
                    st.forget_multi();
                }
            }
        }
        Action::GroupCue(id)
            if show
                .cue(id)
                .is_some_and(|c| timeline::list_tab::is_timeline_list(show, c.list)) =>
        {
            engine.log(timeline::list_tab::NO_GROUPS);
        }
        Action::GroupCue(id) => {
            // Several picked cues go into one new group.
            let picked = st.selection(show);
            if picked.len() > 1 && picked.contains(&id) {
                if let Some(g) = show.group_cues(&picked) {
                    engine.playhead = engine.playhead.map(|p| show.playhead_for(p));
                    st.selected = Some(g);
                    st.forget_multi();
                    st.scroll_to_selected = true;
                }
            } else if let Some(i) = show.cue_index(id)
                && let Some(g) = show.group_cue(i)
            {
                if engine.playhead == Some(id) {
                    engine.playhead = Some(g);
                }
                st.selected = Some(g);
                st.scroll_to_selected = true;
            }
        }
        Action::Ungroup(id) => {
            if let Some(i) = show.cue_index(id) {
                let first_child = show.children(id).first().map(|c| c.id);
                show.ungroup(i);
                let next = first_child.or_else(|| show.cues.get(i).map(|c| c.id));
                if st.selected == Some(id) {
                    select(show, st, engine, next);
                } else if engine.playhead == Some(id) {
                    engine.playhead = next;
                }
            }
        }
        Action::MoveIntoGroup(id, group) => {
            // Several picked cues all go into the group.
            let picked = st.selection(show);
            if picked.len() > 1 && picked.contains(&id) {
                if show.move_cues(&picked, DropAt::Into(group)) {
                    if let Some(g) = show.cue_index(group)
                        && let CueKind::Group(g) = &mut show.cues[g].kind
                    {
                        g.collapsed = false;
                    }
                    engine.playhead = engine.playhead.map(|p| show.playhead_for(p));
                    st.select_many(picked, id);
                    st.scroll_to_selected = true;
                }
            } else if let Some(i) = show.cue_index(id)
                && show.move_into(i, group)
            {
                if let Some(g) = show.cue_index(group)
                    && let CueKind::Group(g) = &mut show.cues[g].kind
                {
                    g.collapsed = false;
                }
                select(show, st, engine, Some(id));
                st.scroll_to_selected = true;
            }
        }
        Action::MoveOutOfGroup(id) => {
            if let Some(i) = show.cue_index(id)
                && show.move_out(i)
            {
                select(show, st, engine, Some(id));
                st.scroll_to_selected = true;
            }
        }
        Action::AddDisplay => {
            let id = show.add_display();
            st.reveal_display.set(Some(id));
        }
        Action::AddCanvas => {
            let id = show.add_canvas();
            st.reveal_display.set(Some(id));
        }
        Action::PutOnScreen(o, s) => {
            let feed = crate::stage3d::Feed::whole_picture(show, o);
            if stage_edit::feed_choices(show).iter().any(|(c, _)| *c == o)
                && let Some(s) = show.stage3d.surface_mut(s)
            {
                s.feed = feed;
            }
        }
        Action::OpenScreen(s) => {
            st.stage.picked = Some(s);
            st.stage.tab = stage_edit::StageTab::Screens;
            st.layout.open(Pane::Settings);
            st.settings_page = SettingsPage::Stage3d;
        }
        Action::OpenProjector(p) => {
            st.stage.projectors.picked = Some(p);
            st.stage.tab = stage_edit::StageTab::Projectors;
            st.layout.open(Pane::Settings);
            st.settings_page = SettingsPage::Stage3d;
        }
        Action::AddBlendedPair => {
            let (picture, _, _) = show.add_blended_pair(1920, 1080, 0.15);
            st.reveal_display.set(Some(picture));
        }
        Action::OpenAlign => {
            st.align.open = true;
            st.align.applied = None;
        }
        Action::ApplyAlignment => {
            if let crate::align::session::Status::Solved(o) = &st.align.status
                && st.align.epoch == st.show_epoch
            {
                let o = o.clone();
                match crate::align::session::apply(show, &o, &st.align.light) {
                    Ok((_, words)) => {
                        log::info!("align: {words}");
                        st.align.applied = Some(words);
                        st.align.corners = None;
                        // A capture with projectors on the 3D stage too keeps
                        // its 3D part: they can still be placed.
                        st.align.status = if crate::align::place::targets(show, &o.stage).is_empty()
                        {
                            crate::align::session::Status::Idle
                        } else {
                            crate::align::session::Status::Solved(std::sync::Arc::new(
                                crate::align::session::Outcome {
                                    solved: crate::align::solve::Solved::none(vec![
                                        "The warps and blends are applied. The projectors \
                                             on the 3D stage can still be placed, below."
                                            .into(),
                                    ]),
                                    still: o.still.clone(),
                                    displays: Vec::new(),
                                    decoded: Vec::new(),
                                    stage: o.stage.clone(),
                                },
                            ))
                        };
                    }
                    Err(e) => {
                        log::warn!("align: {e}");
                        st.align.status = crate::align::session::Status::Failed(e);
                    }
                }
            }
        }
        Action::PlaceOnStage => align_place::apply(show, st),
        Action::ShowPartOf(id, source) => match source {
            None => {
                if let Some(o) = show.outputs.iter_mut().find(|o| o.id == id) {
                    o.part_of = None;
                }
            }
            Some(source) => {
                // The picture it takes a part of needs a size of its own to
                // be bigger than one monitor: twice as wide to start with.
                if let Some(s) = show.outputs.iter_mut().find(|o| o.id == source)
                    && s.picture.is_none()
                {
                    let (w, h) = st
                        .display_states
                        .get(&source)
                        .and_then(|state| match state {
                            DisplayState::Connected(m) | DisplayState::OnMainWindowDisplay(m) => {
                                st.monitors.get(*m).map(|m| m.size)
                            }
                            _ => None,
                        })
                        .unwrap_or((1920, 1080));
                    s.picture = Some((w * 2, h));
                }
                if let Some(o) = show.outputs.iter_mut().find(|o| o.id == id) {
                    o.part_of = Some(PartOf {
                        display: source,
                        area: [0.0, 0.0, 0.5, 1.0],
                    });
                    // It shows the other's picture now, the stage too if
                    // that one shows it: a source of its own would only come
                    // back later, unasked.
                    o.source = None;
                }
            }
        },
        Action::AddAudioOutput => {
            show.add_audio_output();
        }
        Action::RemoveAudioOutput(id) => show.remove_audio_output(id),
        Action::AddBus => {
            show.add_bus();
        }
        Action::RemoveBus(id) => show.remove_bus(id),
        Action::ResetBus(id) => engine.reset_bus(id),
        Action::SetMaster(m, level, off) => {
            engine.set_master(m, level, off);
        }
        Action::ResetMaster(m) => {
            engine.reset_master(m);
        }
        Action::RemoveOutput(id) => {
            show.remove_output(id);
            if st.area_edit == Some(id) {
                st.area_edit = None;
            }
            if st.geometry_edit == Some(id) {
                st.geometry_edit = None;
            }
        }
        Action::Quit => leave::ask(leave::Leave::Quit, show, engine, st),
    }
}

#[cfg(test)]
#[path = "ui/fine_tune_tests.rs"]
mod fine_tune_tests;

#[cfg(test)]
#[path = "ui/follow_timecode_tests.rs"]
mod follow_timecode_tests;

#[cfg(test)]
#[path = "ui/audition_tests.rs"]
mod audition_tests;

#[cfg(test)]
#[path = "ui/flags_tests.rs"]
mod flags_tests;

#[cfg(test)]
#[path = "ui/projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
#[path = "ui/preview_edit_tests.rs"]
mod preview_edit_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn pointers_and_shortcuts_are_drawn_with_real_characters_not_boxes() {
        let ctx = egui::Context::default();
        super::setup_style(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let mut texts: Vec<String> = super::settings::SECTIONS.iter().map(|s| s.path()).collect();
        for (keys, what) in super::keys::KEYS {
            texts.push(keys.into());
            texts.push(what.into());
        }
        texts.push("Ctrl+↑ / Ctrl+↓ → ▸".into());
        let font = egui::FontId::proportional(14.0);
        for text in texts {
            let ok = ctx.fonts_mut(|f| f.has_glyphs(&font, &text));
            assert!(
                ok,
                "a character of {text:?} has no glyph in the proportional font"
            );
        }
    }

    /// Every mark the status bar's chips and the Editor's fold use is in one of the fonts.
    #[test]
    fn every_status_mark_is_in_a_font_not_drawn_as_a_box() {
        let defs = super::fonts();
        let fonts: Vec<ab_glyph::FontRef> = defs.families[&egui::FontFamily::Proportional]
            .iter()
            .map(|name| ab_glyph::FontRef::try_from_slice(&defs.font_data[name].font).unwrap())
            .collect();
        let held = |c: char| {
            use ab_glyph::Font;
            fonts.iter().any(|f| f.glyph_id(c).0 != 0)
        };
        let marks = [
            "✔", "⚠", "🔋", "🔊", "🔇", "⏰", "ℹ", "⏱", "☀", "●", "🗋", "🔒", "⏳", "🖧", "⛔", "▾",
            "▸",
        ];
        let missing: Vec<&str> = marks
            .iter()
            .copied()
            .filter(|m| !m.chars().all(held))
            .collect();
        assert!(missing.is_empty(), "drawn as a box: {missing:?}");
    }

    /// Every cue type's icon (the cue list, *Cue ▸ Add*) is in one of the interface's fonts.
    /// Read from the fonts' own character tables (`ab_glyph`): egui's `has_glyphs` answers no for
    /// characters only its emoji fonts hold, though it draws them.
    #[test]
    fn every_cue_icon_is_in_a_font_not_drawn_as_a_box() {
        use crate::show::CueType::*;
        let defs = super::fonts();
        let fonts: Vec<ab_glyph::FontRef> = defs.families[&egui::FontFamily::Proportional]
            .iter()
            .map(|name| ab_glyph::FontRef::try_from_slice(&defs.font_data[name].font).unwrap())
            .collect();
        let held = |c: char| {
            use ab_glyph::Font;
            fonts.iter().any(|f| f.glyph_id(c).0 != 0)
        };
        let mut missing = Vec::new();
        for t in [
            Video, Image, Audio, Fade, Stop, Wait, Group, Text, Shape, Camera, Send, LiveAudio,
            Control, Clock, Timer, Timecode,
        ] {
            for c in t.icon().chars().filter(|c| !held(*c)) {
                missing.push(format!("{} ({c} U+{:04X})", t.label(), c as u32));
            }
        }
        assert!(missing.is_empty(), "icons drawn as a box: {missing:?}");
    }

    #[test]
    fn every_import_of_a_deck_gets_a_folder_of_its_own_and_touches_nothing_there() {
        let dir = std::env::temp_dir().join(format!("newq_deck_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Somebody's own pictures in the folder a name like "Act1 slides" would make.
        let theirs = dir.join("Act1 slides");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("mine.png"), "x").unwrap();
        let deck = dir.join("Act1.pptx");
        let a = deck_pictures_folder(&deck);
        let b = deck_pictures_folder(&deck);
        assert_ne!(
            a, b,
            "a second import must not share the first one's folder"
        );
        assert!(a.is_dir() && b.is_dir());
        assert!(a.starts_with(&theirs));
        assert!(theirs.join("mine.png").exists());
        assert_eq!(std::fs::read_dir(&a).unwrap().count(), 0, "new and empty");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    /// Run one egui frame of the corner-pin handles with the given input events.
    fn frame(ctx: &egui::Context, t: f64, events: Vec<Event>, screen: Rect, corners: &mut Corners) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(t),
            events,
            ..Default::default()
        };
        let sel = Cell::new(None);
        let mut out = ctx.run_ui(input, |ui| {
            corner_handles(ui, screen, OutputId(1), corners, &sel)
        });
        out.textures_delta.clear();
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    /// Press on `from`, drag to `to` over several frames, release in the same
    /// frame as the last move. `t` is egui's clock, which must keep moving
    /// forward between drags.
    fn drag(
        ctx: &egui::Context,
        t: &mut f64,
        screen: Rect,
        corners: &mut Corners,
        from: Pos2,
        to: Pos2,
    ) {
        let mut step = |events: Vec<Event>, corners: &mut Corners| {
            *t += 1.0 / 60.0;
            frame(ctx, *t, events, screen, corners);
        };
        step(vec![Event::PointerMoved(from)], corners);
        step(vec![button(from, true)], corners);
        for i in 1..8 {
            let p = from + (to - from) * (i as f32 / 8.0);
            step(vec![Event::PointerMoved(p)], corners);
        }
        step(vec![Event::PointerMoved(to), button(to, false)], corners);
        step(vec![], corners);
    }

    #[test]
    fn dragging_a_corner_handle_moves_that_corner() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(100.0, 100.0), vec2(320.0, 180.0));
        let mut corners = Corners::default();
        let mut t = 0.0;
        // Drag the top-left handle 20% right and 20% down.
        drag(
            &ctx,
            &mut t,
            screen,
            &mut corners,
            screen.min,
            pos2(164.0, 136.0),
        );
        let [x, y] = corners.0[0];
        assert!(
            (x - 0.2).abs() < 0.002 && (y - 0.2).abs() < 0.002,
            "{:?}",
            corners.0
        );
        assert_eq!(
            corners.0[1..],
            Corners::default().0[1..],
            "other corners unchanged"
        );
        // Drag the bottom-right handle out past the screen edge.
        drag(
            &ctx,
            &mut t,
            screen,
            &mut corners,
            screen.max,
            screen.max + vec2(32.0, 18.0),
        );
        let [x, y] = corners.0[2];
        assert!(
            (x - 1.1).abs() < 0.002 && (y - 1.1).abs() < 0.002,
            "{:?}",
            corners.0
        );
    }

    #[test]
    fn dragging_inside_an_area_moves_it_and_keeps_it_on_the_display() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(100.0, 100.0), vec2(320.0, 180.0));
        let mut area = Corners::rect(0.0, 0.0, 0.5, 1.0);
        let mut t = 0.0;
        let mut run = |area: &mut Corners, from: Pos2, to: Pos2| {
            let mut step = |events: Vec<Event>, area: &mut Corners| {
                t += 1.0 / 60.0;
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                    time: Some(t),
                    events,
                    ..Default::default()
                };
                let sel = Cell::new(None);
                let mut out = ctx.run_ui(input, |ui| {
                    area_handles(ui, screen, OutputId(7), area, &sel)
                });
                out.textures_delta.clear();
            };
            step(vec![Event::PointerMoved(from)], area);
            step(vec![button(from, true)], area);
            for i in 1..8 {
                step(
                    vec![Event::PointerMoved(from + (to - from) * (i as f32 / 8.0))],
                    area,
                );
            }
            step(vec![Event::PointerMoved(to), button(to, false)], area);
            step(vec![], area);
        };
        // Drag the middle of the left half 25% of the width to the right.
        let mid = pos2(180.0, 190.0);
        run(&mut area, mid, mid + vec2(80.0, 0.0));
        let r = area.as_rect().expect("still a rectangle");
        assert!((r[0] - 0.25).abs() < 0.002 && r[1] == 0.0, "{r:?}");
        assert!(
            (r[2] - 0.5).abs() < 1e-5 && (r[3] - 1.0).abs() < 1e-5,
            "{r:?}"
        );
        // Dragging far past the right edge stops at the edge.
        let mid = pos2(260.0, 190.0);
        run(&mut area, mid, mid + vec2(400.0, 50.0));
        let r = area.as_rect().expect("still a rectangle");
        assert!((r[0] - 0.5).abs() < 1e-5 && r[1].abs() < 1e-5, "{r:?}");
        // A corner can't leave the display either.
        run(&mut area, pos2(420.0, 280.0), pos2(500.0, 330.0));
        assert_eq!(area.0[2], [1.0, 1.0]);
    }

    #[test]
    fn dragging_empty_space_moves_nothing() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(100.0, 100.0), vec2(320.0, 180.0));
        let mut corners = Corners::default();
        let mut t = 0.0;
        drag(
            &ctx,
            &mut t,
            screen,
            &mut corners,
            screen.center(),
            screen.center() + vec2(50.0, 50.0),
        );
        assert!(corners.is_identity());
    }

    #[test]
    fn a_mesh_point_nudges_by_pixels_within_its_range() {
        let size = (1000, 500);
        let mut p = [0.5, 0.5];
        nudge_point(&mut p, vec2(1.0, 0.0), size, -0.5..=1.5);
        assert_eq!(p, [0.501, 0.5]);
        nudge_point(&mut p, vec2(0.0, -5.0), size, -0.5..=1.5);
        assert_eq!(p, [0.501, 0.49]);
        let mut edge = [1.499, 0.0];
        nudge_point(&mut edge, vec2(5.0, 0.0), size, -0.5..=1.5);
        assert_eq!(edge[0], 1.5);
    }

    #[test]
    fn nudging_moves_by_whole_pixels_and_stays_in_range() {
        let size = (1000, 500);
        // A corner: 1 px right from the nearest whole pixel, then 5 px up.
        let mut c = Corners::default();
        c.0[0] = [0.1003, 0.2];
        nudge(&mut c, Some(0), vec2(1.0, 0.0), size, -0.5..=1.5);
        assert_eq!(c.0[0], [0.101, 0.2]);
        nudge(&mut c, Some(0), vec2(0.0, -5.0), size, -0.5..=1.5);
        assert_eq!(c.0[0], [0.101, 0.19]);
        assert_eq!(c.0[1..], Corners::default().0[1..]);
        // A corner stops at the edge of its range.
        nudge(&mut c, Some(2), vec2(5.0, 5.0), size, 0.0..=1.0);
        assert_eq!(c.0[2], [1.0, 1.0]);
        // A whole area moves together and stops at the display's edge.
        let mut a = Corners::rect(0.5, 0.0, 0.5, 1.0);
        nudge(&mut a, None, vec2(-5.0, 0.0), size, 0.0..=1.0);
        let r = a.as_rect().expect("still a rectangle");
        assert!(
            (r[0] - 0.495).abs() < 1e-6 && (r[2] - 0.5).abs() < 1e-6,
            "{r:?}"
        );
        nudge(&mut a, None, vec2(0.0, 1.0), size, 0.0..=1.0);
        // An area wider than it may be (an older show's) is moved to the
        // edge, where `clamp` would have panicked on its bounds.
        let mut wide = Corners::rect(-0.2, 0.0, 1.5, 1.0);
        nudge(&mut wide, None, vec2(3.0, 0.0), size, 0.0..=1.0);
        assert!((wide.bounds()[0] - 0.0).abs() < 1e-6, "{wide:?}");
        assert_eq!(within(5.0, 0.0, 1.0), 1.0);
        assert_eq!(within(-5.0, 0.0, 1.0), 0.0);
        assert_eq!(within(0.5, 0.0, 1.0), 0.5);
        assert_eq!(within(0.5, 2.0, 1.0), 2.0, "bounds the wrong way round");
        assert_eq!(
            within(0.5, 0.0, f64::NAN),
            0.0,
            "a length that is no number"
        );
        assert_eq!(within(0.5, f64::NAN, 1.0), 0.5);
        assert_eq!(a.bounds()[1], 0.0, "already at the bottom");
    }

    /// Run `keyboard` for one frame of key presses.
    fn keys(st: &UiState, keys: &[(Key, egui::Modifiers)]) -> Vec<Action> {
        keys_with(&Show::default(), st, keys)
    }

    fn keys_with(show: &Show, st: &UiState, keys: &[(Key, egui::Modifiers)]) -> Vec<Action> {
        let ctx = egui::Context::default();
        let events = keys
            .iter()
            .map(|&(key, modifiers)| Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            })
            .collect();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| keyboard(ui.ctx(), show, st, &mut actions));
        out.textures_delta.clear();
        actions
    }

    #[test]
    fn in_show_mode_right_and_left_are_the_remotes_forward_and_back() {
        use egui::Modifiers as M;
        let show = Show::default();
        let mut st = UiState::default();
        // Editing: the arrows are for the cue list and the corners, not the remote.
        assert!(keys_with(&show, &st, &[(Key::ArrowRight, M::NONE)]).is_empty());
        assert!(keys_with(&show, &st, &[(Key::ArrowLeft, M::NONE)]).is_empty());
        st.show_mode = true;
        let a = keys_with(&show, &st, &[(Key::ArrowRight, M::NONE)]);
        assert!(matches!(a.as_slice(), [Action::Remote(Button::Go)]));
        let a = keys_with(&show, &st, &[(Key::PageDown, M::NONE)]);
        assert!(matches!(a.as_slice(), [Action::Remote(Button::Go)]));
        let a = keys_with(&show, &st, &[(Key::ArrowLeft, M::NONE)]);
        assert!(matches!(a.as_slice(), [Action::Remote(Button::Back)]));
        let a = keys_with(&show, &st, &[(Key::PageUp, M::NONE)]);
        assert!(matches!(a.as_slice(), [Action::Remote(Button::Back)]));
        // With a modifier it is something else (Shift+arrows select, say).
        assert!(keys_with(&show, &st, &[(Key::ArrowRight, M::COMMAND)]).is_empty());
    }

    #[test]
    fn arrow_keys_move_a_selected_corner_instead_of_the_cue_selection() {
        use egui::Modifiers as M;
        let mut st = UiState {
            geometry_edit: Some(OutputId(1)),
            ..Default::default()
        };
        let presses = [
            (Key::ArrowRight, M::NONE),
            (Key::ArrowDown, M::SHIFT),
            (Key::ArrowUp, M::COMMAND),
        ];
        // Nothing selected: Up/Down pick cues, Ctrl+Up moves the cue.
        let a = keys(&st, &presses);
        assert!(matches!(
            a[..],
            [Action::Move(-1), Action::SelectRelative(1)]
        ));

        st.handle_sel.set(Some(HandleSel {
            quad: Quad::Pin(OutputId(1)),
            corner: Some(0),
        }));
        let a = keys(&st, &presses);
        assert!(
            matches!(a[..], [Action::Nudge(d), Action::Move(-1)] if d == vec2(1.0, 5.0)),
            "{} actions",
            a.len()
        );

        // Once its editor is closed, the arrows pick cues again.
        st.geometry_edit = None;
        let a = keys(&st, &[(Key::ArrowDown, M::NONE)]);
        assert!(matches!(a[..], [Action::SelectRelative(1)]));
    }

    #[test]
    fn clicking_a_handle_selects_it_and_clicking_elsewhere_deselects() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(100.0, 100.0), vec2(320.0, 180.0));
        let mut area = Corners::rect(0.0, 0.0, 0.5, 1.0);
        let sel = Cell::new(None);
        let mut t = 0.0;
        let mut click = |at: Pos2| {
            for events in [
                vec![Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![button(at, false)],
                vec![],
            ] {
                t += 1.0 / 60.0;
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                    time: Some(t),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    area_handles(ui, screen, OutputId(7), &mut area, &sel)
                });
                out.textures_delta.clear();
            }
        };
        let q = Quad::Area(OutputId(7));
        // The top-right corner of the left half.
        click(pos2(260.0, 100.0));
        assert_eq!(
            sel.get(),
            Some(HandleSel {
                quad: q,
                corner: Some(1)
            })
        );
        // Inside the area: all of it.
        click(pos2(180.0, 190.0));
        assert_eq!(
            sel.get(),
            Some(HandleSel {
                quad: q,
                corner: None
            })
        );
        // Outside it.
        click(pos2(380.0, 190.0));
        assert_eq!(sel.get(), None);
        assert_eq!(
            area.as_rect(),
            Some([0.0, 0.0, 0.5, 1.0]),
            "clicks move nothing"
        );
    }

    /// A show of `a`, a group `G` holding `b` and `c`, and `d`.
    fn grouped_show() -> Show {
        let mut show = Show::default();
        for n in ["a", "b", "c", "d"] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = n.into();
            show.cues.push(c);
        }
        let g = show.group_cue(1).unwrap();
        show.move_into(3, g);
        show
    }

    /// Click `at` on a fresh cue list and return what it asked for.
    fn click_list(show: &Show, at: Pos2) -> Vec<Action> {
        let ctx = egui::Context::default();
        let mut engine = Engine::for_tests();
        let mut st = UiState::default();
        let mut actions = Vec::new();
        let mut t = 0.0;
        for events in [
            vec![],
            vec![Event::PointerMoved(at)],
            vec![button(at, true)],
            vec![button(at, false)],
            vec![],
        ] {
            t += 1.0 / 60.0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            actions.clear();
            let mut out = ctx.run_ui(input, |ui| {
                cue_list(ui, show, &mut engine, &mut st, &mut actions)
            });
            out.textures_delta.clear();
            if !actions.is_empty() {
                return actions;
            }
        }
        actions
    }

    #[test]
    fn the_fold_arrow_toggles_a_group_and_the_rest_of_the_row_selects_it() {
        let show = grouped_show();
        let group = show.cues[1].id;
        // Scan where the name column starts for the arrow (past the number,
        // icon and picture columns), and a plain part of the row for selecting.
        let mut toggles = Vec::new();
        let mut selects = Vec::new();
        for y in (0..170).step_by(4) {
            for x in (100..210).step_by(2) {
                let at = pos2(x as f32, y as f32);
                let actions = click_list(&show, at);
                let toggled = actions
                    .iter()
                    .any(|a| matches!(a, Action::ToggleGroup(id) if *id == group));
                if toggled {
                    assert!(
                        !actions.iter().any(|a| matches!(a, Action::Select(_))),
                        "the arrow also selected the row at {at:?}"
                    );
                    toggles.push(at);
                }
            }
            selects.push((
                pos2(300.0, y as f32),
                click_list(&show, pos2(300.0, y as f32)),
            ));
        }
        assert!(!toggles.is_empty(), "no click toggled the group");
        let (x0, x1) = toggles.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p.x), hi.max(p.x))
        });
        let (y0, y1) = toggles.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p.y), hi.max(p.y))
        });
        assert!(
            x1 - x0 < FOLD_W + 3.0 && y1 - y0 < ROW_H,
            "{x0}..{x1} {y0}..{y1}"
        );
        // Clicking the group's name, in the same row, selects the group instead.
        let name = pos2(x1 + FOLD_W + 20.0, (y0 + y1) / 2.0);
        let actions = click_list(&show, name);
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::Select(id) if *id == group)),
            "no select at {name:?}"
        );
        // All four visible kinds of row can be selected: a, the group, b, c and d.
        let mut ids: Vec<CueId> = selects
            .iter()
            .flat_map(|(_, a)| a.iter())
            .filter_map(|a| match a {
                Action::Select(id) => Some(*id),
                _ => None,
            })
            .collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 5, "every row should be clickable: {ids:?}");
    }

    #[test]
    fn collapsed_children_are_not_listed() {
        let mut show = grouped_show();
        let kids: Vec<CueId> = show
            .children(show.cues[1].id)
            .iter()
            .map(|c| c.id)
            .collect();
        if let CueKind::Group(g) = &mut show.cues[1].kind {
            g.collapsed = true;
        }
        let mut seen = std::collections::HashSet::new();
        for y in (0..160).step_by(4) {
            for a in click_list(&show, pos2(200.0, y as f32)) {
                if let Action::Select(id) = a {
                    seen.insert(id);
                }
            }
        }
        assert!(kids.iter().all(|k| !seen.contains(k)), "{seen:?}");
        assert_eq!(seen.len(), 3, "a, the group and d remain");
    }

    fn running() -> (Show, Engine, UiState) {
        let show = grouped_show();
        let mut engine = Engine::for_tests();
        let mut st = UiState::default();
        engine.playhead = Some(show.cues[0].id);
        st.selected = engine.playhead;
        (show, engine, st)
    }

    fn number(show: &Show, n: &str) -> CueId {
        show.cues.iter().find(|c| c.number == n).unwrap().id
    }

    fn is_playing(e: &Engine, id: CueId) -> bool {
        matches!(e.status(id), CueStatus::Playing { .. })
    }

    #[test]
    fn a_test_show_takes_the_place_of_the_show_and_gives_it_back_untouched() {
        let (mut show, mut e, mut st) = running();
        // A 3D stage: a display showing it, another feeding a screen and a
        // projector; its corners being lined up, a preview pane showing it.
        let (shown, fed) = (show.outputs[0].id, show.add_display());
        show.outputs[0].source = Some(Default::default());
        let screen = show.add_surface(None);
        show.stage3d.surface_mut(screen).unwrap().feed =
            crate::stage3d::Feed::whole_picture(&show, fed);
        let p = show.add_projector();
        show.projector_mut(p).unwrap().display = Some(fed);
        st.geometry_edit = Some(fed);
        st.area_edit = Some(fed);
        st.multiview_editor = Some(0);
        st.layout.preview_mut(0).output = Some(fed);
        let layout_before = serde_json::to_string(&st.layout.previews).unwrap();
        let before = serde_json::to_string(&show).unwrap();
        // A show with a file, a history, a selection, a search and a place in a list.
        let dir = std::env::temp_dir().join(format!("newq_test_stash_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mine.newq");
        show.save(&path).unwrap();
        let on_disk = std::fs::read(&path).unwrap();
        st.show_path = Some(path.clone());
        st.saved_json = Some(before.clone());
        st.history.reset(before.clone());
        st.history.observe(&format!("{before} "), 1.0);
        st.history.observe(&format!("{before} "), 3.0);
        assert!(st.history.can_undo());
        st.cue_filter = "x".into();
        st.selected = Some(number(&show, "3"));
        e.playhead = Some(number(&show, "3"));
        e.set_paused(true);
        let (sel, head) = (st.selected, e.playhead);
        assert!(st.test_refusal().is_none());

        let mut test = Show::default();
        let c = test.make_cue(CueType::Wait, None, 0);
        let first = c.id;
        test.cues.push(c);
        let stash = st.begin_test(&mut show, &mut e, test);
        assert_eq!(show.cues.len(), 1);
        assert!(st.test_locked && st.show_mode && !st.dirty && st.show_path.is_none());
        assert_eq!(e.playhead, Some(first));
        assert!(!e.paused);
        // No edit is left naming the user's displays.
        assert_eq!((st.geometry_edit, st.area_edit), (None, None));
        assert_eq!(st.multiview_editor, None);
        // A preview drawn during the test shows the test's display, and its
        // pane keeps the user's choice for afterwards.
        st.previews = show.outputs.iter().map(|o| preview(o.id.0)).collect();
        let (_, modes) = two_panes(&mut st, &mut show, &[0], 2);
        assert_eq!(modes.len(), 1);
        assert_eq!(
            serde_json::to_string(&st.layout.previews).unwrap(),
            layout_before
        );
        // Nothing can edit it, save it over the real one, or open another.
        for a in [
            Action::Delete,
            Action::AddCue(CueType::Wait),
            Action::Save,
            Action::SaveAs,
            Action::SaveShowTo(path.clone()),
            Action::New,
            Action::Open,
            Action::SetShowMode(false),
            Action::ToggleShowMode,
            Action::Undo,
        ] {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert_eq!(show.cues.len(), 1);
        assert!(st.show_mode && st.saving.is_none() && st.dialog.is_none());
        assert!(
            std::fs::read(&path).unwrap() == on_disk,
            "the file was written"
        );
        // It still runs.
        apply(Action::Go, &mut show, &mut e, &mut st);
        assert!(e.is_active());

        st.end_test(&mut show, &mut e, stash);
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
        assert!(
            show.shows_stage(shown),
            "the stage, its feeds and source are back"
        );
        assert_eq!(st.layout.preview(0).output, Some(fed));
        assert!(!st.test_locked && !st.show_mode && !st.dirty);
        assert_eq!(st.show_path.as_deref(), Some(path.as_path()));
        assert_eq!((st.selected, e.playhead), (sel, head));
        assert_eq!(st.cue_filter, "x");
        assert!(st.history.can_undo(), "the undo history is back");
        assert!(e.paused && !e.is_active());
        assert!(std::fs::read(&path).unwrap() == on_disk);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_parts_of_one_run_put_the_show_aside_once_and_back_once() {
        let (mut show, mut e, mut st) = running();
        let before = serde_json::to_string(&show).unwrap();
        st.cue_filter = "x".into();
        let part = |name: &str| {
            let mut s = Show {
                name: name.into(),
                ..Default::default()
            };
            let c = s.make_cue(CueType::Wait, None, 0);
            s.cues.push(c);
            s
        };
        // The first part: more follow, so its end keeps the show aside.
        st.test_carry.keep = true;
        let stash = st.begin_test(&mut show, &mut e, part("one"));
        st.end_test(&mut show, &mut e, stash);
        assert!(st.holds_test() && st.test_locked);
        assert_eq!(show.name, "one", "the test show stays in place");
        // The last part gets the same stash back from its own begin.
        st.test_carry.keep = false;
        let stash = st.begin_test(&mut show, &mut e, part("two"));
        assert!(!st.holds_test());
        assert_eq!(show.name, "two");
        st.end_test(&mut show, &mut e, stash);
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
        assert!(!st.test_locked && st.cue_filter == "x");
        // A run that ends between parts is put back by `release_test`.
        st.test_carry.keep = true;
        let stash = st.begin_test(&mut show, &mut e, part("three"));
        st.end_test(&mut show, &mut e, stash);
        st.release_test(&mut show, &mut e);
        assert!(!st.holds_test() && !st.test_locked && !st.test_carry.keep);
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
        // Nothing held: nothing to do.
        st.release_test(&mut show, &mut e);
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
    }

    #[test]
    fn quitting_during_a_test_does_not_ask_to_save_the_test_show() {
        let (mut show, mut e, mut st) = running();
        st.dirty = true;
        st.test_locked = true;
        st.show_mode = true;
        // The test's cues play, but nothing is asked: straight through.
        e.fire(&show, show.cues[0].id);
        apply(Action::Quit, &mut show, &mut e, &mut st);
        assert!(st.quit_now && st.question.is_none());
    }

    #[test]
    fn a_test_will_not_start_over_unsaved_work() {
        let (_show, _e, mut st) = running();
        st.dirty = true;
        assert!(st.test_refusal().unwrap().contains("Save your show first"));
    }

    #[test]
    fn remote_fire_and_stop_work_by_cue_number() {
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        run_remote(Command::Fire("4".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        assert_eq!(
            e.playhead,
            Some(show.cues[0].id),
            "firing leaves the playhead"
        );
        run_remote(Command::Stop("4".into()), &mut show, &mut e, &mut st);
        assert!(!is_playing(&e, d));
        run_remote(Command::Fire(" 4 ".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d), "stray spaces in the number are fine");
        run_remote(Command::StopAll, &mut show, &mut e, &mut st);
        assert!(!e.is_active());
    }

    #[test]
    fn remote_go_and_go_cue() {
        let (mut show, mut e, mut st) = running();
        let (a, d) = (number(&show, "1"), number(&show, "4"));
        run_remote(Command::Go, &mut show, &mut e, &mut st);
        assert!(is_playing(&e, a));
        assert_eq!(st.selected, e.playhead, "the list follows the playhead");
        // GO on a cue by number selects it, fires it, and moves on.
        run_remote(Command::GoCue("4".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        assert_eq!(e.playhead, None, "cue 4 is last");
        // Cue 2 is inside a group: GO fires the whole group.
        let (mut show, mut e, mut st) = running();
        let group = show.cues[1].id;
        run_remote(Command::GoCue("2".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, group));
    }

    #[test]
    fn a_second_go_within_the_guard_is_ignored_whichever_way_it_comes() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let ms = |n: u64| Some(t0 + Duration::from_millis(n));
        // Off, as every show from before it: two GOs at once both go.
        let (mut show, mut e, mut st) = running();
        let (a, group) = (number(&show, "1"), show.cues[1].id);
        st.go_guard.now = ms(0);
        go_key(&mut show, &mut e, &mut st);
        run_remote(Command::Go, &mut show, &mut e, &mut st);
        assert!(is_playing(&e, a) && is_playing(&e, group));
        // On: the key fires cue 1; a remote's GO and the button's soon after
        // do nothing, and the playhead stays on the group.
        let (mut show, mut e, mut st) = running();
        show.go_guard_ms = 300;
        st.go_guard.now = ms(0);
        go_key(&mut show, &mut e, &mut st);
        assert!(is_playing(&e, a));
        assert_eq!(e.playhead, Some(group));
        st.go_guard.now = ms(100);
        run_remote(Command::Go, &mut show, &mut e, &mut st);
        st.go_guard.now = ms(250);
        apply(Action::Go, &mut show, &mut e, &mut st);
        assert!(!is_playing(&e, group), "a second GO within 300 ms");
        assert_eq!(e.playhead, Some(group));
        // The GOs turned away don't hold it shut: 301 ms after the first, GO.
        st.go_guard.now = ms(301);
        run_remote(Command::Go, &mut show, &mut e, &mut st);
        assert!(is_playing(&e, group));
    }

    #[test]
    fn remote_playhead_moves_over_whole_groups() {
        let (mut show, mut e, mut st) = running();
        let (group, d) = (show.cues[1].id, number(&show, "4"));
        run_remote(Command::PlayheadNext, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(group));
        run_remote(Command::PlayheadNext, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(d), "children are skipped");
        run_remote(Command::PlayheadNext, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(d), "the end of the list stops it");
        run_remote(Command::PlayheadPrevious, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(group));
        assert_eq!(st.selected, Some(group));
        run_remote(Command::Select("1".into()), &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(number(&show, "1")));
        run_remote(Command::PlayheadPrevious, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(number(&show, "1")), "the start stops it");
    }

    /// A, then a "start first and enter" group G [1, 2, 3], then B: wait cues.
    fn enter_show() -> (Show, CueId, CueId, [CueId; 3], CueId) {
        let mut show = Show::default();
        let add = |show: &mut Show, ty: CueType, parent: Option<CueId>| {
            let mut c = show.make_cue(ty, None, show.cues.len());
            if let CueKind::Wait(w) = &mut c.kind {
                w.duration = 60.0;
            }
            if let CueKind::Group(g) = &mut c.kind {
                g.mode = GroupMode::Enter;
            }
            c.parent = parent;
            let id = c.id;
            show.cues.push(c);
            id
        };
        let a = add(&mut show, CueType::Wait, None);
        let g = add(&mut show, CueType::Group, None);
        let kids = [0, 1, 2].map(|_| add(&mut show, CueType::Wait, Some(g)));
        let b = add(&mut show, CueType::Wait, None);
        (show, a, g, kids, b)
    }

    #[test]
    fn picking_a_child_of_an_entered_group_keeps_the_playhead_on_it() {
        let (mut show, a, g, kids, b) = enter_show();
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        apply(Action::Select(g), &mut show, &mut e, &mut st);
        apply(Action::Go, &mut show, &mut e, &mut st);
        assert!(is_playing(&e, kids[0]));
        assert_eq!(e.playhead, Some(kids[1]), "GO went in");
        // Pick the third child: the playhead stays on it, and GO fires it.
        apply(Action::Select(kids[2]), &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(kids[2]));
        apply(Action::Go, &mut show, &mut e, &mut st);
        assert!(is_playing(&e, kids[2]) && !is_playing(&e, kids[1]));
        assert_eq!(e.playhead, Some(b));
        // Collapsing the group with a child picked leaves the playhead on it.
        apply(Action::Select(kids[1]), &mut show, &mut e, &mut st);
        apply(Action::ToggleGroup(g), &mut show, &mut e, &mut st);
        assert_eq!(st.selected, Some(g));
        assert_eq!(e.playhead, Some(kids[1]));
        // Its row shows the playhead (the child's is hidden).
        assert!(marks_playhead(&show, e.playhead, &show.cues[1]));
        assert!(!marks_playhead(&show, e.playhead, &show.cues[0]));
        // Next and Previous step through the entered group's children.
        apply(Action::Select(a), &mut show, &mut e, &mut st);
        let mut seen = Vec::new();
        for _ in 0..6 {
            run_remote(Command::PlayheadNext, &mut show, &mut e, &mut st);
            seen.push(e.playhead.unwrap());
        }
        assert_eq!(seen, vec![g, kids[0], kids[1], kids[2], b, b]);
        run_remote(Command::PlayheadPrevious, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(kids[2]));
        // A child of a group in another mode is still not a place for it.
        if let CueKind::Group(gc) = &mut show.cues[1].kind {
            gc.mode = GroupMode::Playlist;
        }
        apply(Action::Select(kids[2]), &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(g));
    }

    #[test]
    fn the_then_list_and_the_continue_column_go_through_an_entered_group() {
        let (mut show, a, g, kids, b) = enter_show();
        let ids = |v: Vec<&Cue>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(
            ids(modern::upcoming(&show, kids[0], 6)),
            vec![kids[1], kids[2], b]
        );
        assert_eq!(
            ids(modern::upcoming(&show, a, 6)),
            vec![g, kids[1], kids[2], b]
        );
        // The group's own continue isn't shown (nor followed); its children's are.
        for id in [g, kids[0]] {
            let i = show.cue_index(id).unwrap();
            show.cues[i].continue_mode = ContinueMode::AutoContinue;
        }
        assert!(!continue_shown(&show, show.cue(g).unwrap()));
        assert!(continue_shown(&show, show.cue(kids[0]).unwrap()));
        assert!(continue_shown(&show, show.cue(a).unwrap()));
        // A group in a later NewQ's mode can't be made a template.
        let other: GroupMode = serde_json::from_str(r#""Spiral""#).unwrap();
        if let CueKind::Group(gc) = &mut show.cues[1].kind {
            gc.mode = other;
        }
        let before = show.templates.len();
        show.set_template(&show.cues[1].clone());
        assert_eq!(show.templates.len(), before);
    }

    #[test]
    fn a_groups_line_in_the_cue_list_says_its_mode_first_and_short() {
        let (mut show, _, g, kids, _) = enter_show();
        let e = Engine::for_tests();
        let line = |show: &Show| group_target_text(show, &e, show.cue(g).unwrap());
        assert_eq!(line(&show), "enter · 3 cues");
        let set = |show: &mut Show, f: &dyn Fn(&mut crate::show::GroupCue)| {
            if let CueKind::Group(gc) = &mut show.cues[1].kind {
                f(gc);
            }
        };
        set(&mut show, &|g| g.mode = GroupMode::Playlist);
        assert_eq!(line(&show), "in order · 3 cues");
        set(&mut show, &|g| g.looping = true);
        assert_eq!(line(&show), "in order, loop · 3 cues");
        set(&mut show, &|g| g.shuffle = true);
        let next = e.group_next(&show, g).unwrap();
        let n = &show.cue(next).unwrap().number;
        assert_eq!(line(&show), format!("shuffle, loop · next {n}"));
        set(&mut show, &|g| g.mode = GroupMode::Random);
        assert!(line(&show).starts_with("random · next "));
        assert!(kids.contains(&e.group_next(&show, g).unwrap()));
        let other: crate::show::GroupMode = serde_json::from_str(r#""Spiral""#).unwrap();
        set(&mut show, &|g| g.mode = other);
        assert_eq!(line(&show), "a newer NewQ's mode · 3 cues");
    }

    #[test]
    fn remote_pause_resume_and_unknown_cues() {
        let (mut show, mut e, mut st) = running();
        run_remote(Command::Fire("1".into()), &mut show, &mut e, &mut st);
        run_remote(Command::Pause, &mut show, &mut e, &mut st);
        assert!(e.paused);
        run_remote(Command::Resume, &mut show, &mut e, &mut st);
        assert!(!e.paused);
        let before = e.active.len();
        run_remote(Command::Fire("99".into()), &mut show, &mut e, &mut st);
        run_remote(Command::Select("nope".into()), &mut show, &mut e, &mut st);
        assert_eq!(e.active.len(), before);
        assert!(e.messages.back().unwrap().1.contains("nope"));
    }

    #[test]
    fn the_a_key_arms_and_disarms_but_not_while_typing() {
        use egui::Modifiers as M;
        let st = UiState::default();
        let a = keys(&st, &[(Key::A, M::NONE)]);
        assert!(matches!(a[..], [Action::ToggleArmed]));
        // Ctrl+A is not the shortcut.
        assert!(keys(&st, &[(Key::A, M::COMMAND)]).is_empty());
    }

    #[test]
    fn copy_cut_and_paste_work_on_cues_from_the_keyboard_the_menu_and_between_shows() {
        let events = |events: Vec<Event>, st: &UiState| {
            let ctx = egui::Context::default();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                keyboard(ui.ctx(), &Show::default(), st, &mut actions)
            });
            out.textures_delta.clear();
            actions
        };
        let st = UiState::default();
        // Ctrl+C, X and V reach the app as these events.
        assert!(matches!(events(vec![Event::Copy], &st)[..], [Action::Copy]));
        assert!(matches!(events(vec![Event::Cut], &st)[..], [Action::Cut]));
        assert!(matches!(
            events(vec![Event::Paste("text".into())], &st)[..],
            [Action::Paste]
        ));

        let (mut show, mut e, mut st) = running();
        let names = |show: &Show| show.cues.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let first = show.cues[0].id;
        let before = show.cues.len();
        select(&show, &mut st, &mut e, Some(first));
        // Nothing to paste yet.
        apply(Action::Paste, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before);
        // Copy, then paste further down: one more cue, a new one, selected.
        apply(Action::Copy, &mut show, &mut e, &mut st);
        assert_eq!(st.clipboard.len(), 1);
        let last = show.cues.last().unwrap().id;
        select(&show, &mut st, &mut e, Some(last));
        apply(Action::Paste, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before + 1);
        let pasted = show.cues.last().unwrap();
        assert_eq!(pasted.name, show.cues[0].name);
        assert!(pasted.id != first);
        assert_eq!(st.selected, Some(pasted.id));
        // And again: the copy is still there.
        apply(Action::Paste, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before + 2);
        // Cut takes it out and keeps it for pasting.
        let n = show.cues.len();
        let vi = (1..show.cues.len())
            .find(|&i| show.cues[i].parent.is_none() && !show.is_group(i))
            .unwrap();
        let victim = show.cues[vi].id;
        let victim_name = show.cues[vi].name.clone();
        select(&show, &mut st, &mut e, Some(victim));
        apply(Action::Cut, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), n - 1);
        assert!(show.cue(victim).is_none());
        apply(Action::Paste, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), n);
        assert!(names(&show).contains(&victim_name));
        // The copies survive opening another show.
        let mut other = Show::default();
        let (mut e2, mut st2) = (Engine::for_tests(), UiState::default());
        st2.clipboard = std::mem::take(&mut st.clipboard);
        apply(Action::Paste, &mut other, &mut e2, &mut st2);
        assert_eq!(other.cues.len(), 1);
        assert_eq!(other.cues[0].name, victim_name);
        // Show mode refuses a paste and a cut, but not a copy.
        st2.show_mode = true;
        apply(Action::Paste, &mut other, &mut e2, &mut st2);
        assert_eq!(other.cues.len(), 1);
        apply(Action::Cut, &mut other, &mut e2, &mut st2);
        assert_eq!(other.cues.len(), 1);
        apply(Action::Copy, &mut other, &mut e2, &mut st2);
        assert_eq!(st2.clipboard.len(), 1);
    }

    /// The black-level slider is live only where the lift is drawn: with
    /// faded edges and without a blend map.
    #[test]
    fn the_black_level_slider_is_live_only_where_the_lift_is_drawn() {
        let map =
            std::sync::Arc::new(crate::blend::BlendMap::new(2, 2, &[1.0, 1.0, 1.0, 1.0]).unwrap());
        for (left, map, live) in [
            (0.0, None, false),
            (0.1, None, true),
            (0.1, Some(map.clone()), false),
            (0.0, Some(map), false),
        ] {
            let b = crate::show::EdgeBlend {
                left,
                black: 0.01,
                map,
                ..crate::show::EdgeBlend::default()
            };
            assert_eq!(black_level_usable(&b), live, "{left} {:?}", b.map.is_some());
            assert_eq!(b.lifts(), live);
        }
    }

    #[test]
    fn the_2d_apply_keeps_the_3d_part_of_a_capture_with_projectors_on_the_stage() {
        use crate::align::session::Status;
        let (mut show, mut e, mut st) = running();
        let left = show.outputs[0].id;
        let right = show.add_display();
        let mut o = crate::align::tests::outcome_for(left, right);
        // A projector on the 3D stage shows the left display.
        let id = crate::stage3d::ProjectorId(show.alloc_id());
        let mut p = crate::stage3d::Projector::new(id, "Projector 1".into());
        p.display = Some(left);
        show.stage3d.projectors.push(p);
        o.stage = vec![(left, "Left".into(), o.decoded[0].clone())];
        st.align.status = Status::Solved(std::sync::Arc::new(o));
        apply(Action::ApplyAlignment, &mut show, &mut e, &mut st);
        assert!(show.output(left).unwrap().mesh.is_some(), "the 2D applied");
        match &st.align.status {
            Status::Solved(o) => {
                assert!(o.solved.projectors.is_empty(), "no 2D to apply again");
                assert_eq!(o.stage.len(), 1, "the 3D part kept");
            }
            _ => panic!("the 3D part was thrown away"),
        }
        // Without a projector on the stage: done.
        show.stage3d.projectors.clear();
        st.align.status = Status::Solved(std::sync::Arc::new(crate::align::tests::outcome_for(
            left, right,
        )));
        apply(Action::ApplyAlignment, &mut show, &mut e, &mut st);
        assert!(matches!(st.align.status, Status::Idle));
    }

    #[test]
    fn the_alignment_window_writes_nothing_until_apply_and_apply_is_one_undo_step() {
        use crate::align::session::Status;
        let (mut show, mut e, mut st) = running();
        let left = show.outputs[0].id;
        let right = show.add_display();
        apply(Action::OpenAlign, &mut show, &mut e, &mut st);
        assert!(st.align.open);
        let before = serde_json::to_string(&show).unwrap();
        st.history.reset(before.clone());
        // A solved result in the window changes nothing in the show.
        st.align.status = Status::Solved(std::sync::Arc::new(crate::align::tests::outcome_for(
            left, right,
        )));
        assert_eq!(serde_json::to_string(&show).unwrap(), before);
        apply(Action::ApplyAlignment, &mut show, &mut e, &mut st);
        assert!(matches!(st.align.status, Status::Idle));
        assert!(
            st.align
                .applied
                .as_ref()
                .is_some_and(|w| w.contains("Aligned"))
        );
        for id in [left, right] {
            let o = show.output(id).unwrap();
            assert!(o.mesh.is_some() && o.blend.map.is_some() && o.part_of.is_some());
        }
        // One step back to the show as it was.
        let after = serde_json::to_string(&show).unwrap();
        st.history.observe(&after, 1.0);
        st.history
            .observe(&after, 1.0 + crate::history::SETTLE + 0.1);
        assert_eq!(st.history.undo().as_deref(), Some(before.as_str()));
        // Applying with nothing solved does nothing.
        let mut again: Show = serde_json::from_str(&before).unwrap();
        apply(Action::ApplyAlignment, &mut again, &mut e, &mut st);
        assert_eq!(serde_json::to_string(&again).unwrap(), before);
        // Nor does a result captured in another show.
        st.align.status = Status::Solved(std::sync::Arc::new(crate::align::tests::outcome_for(
            left, right,
        )));
        st.show_epoch += 1;
        apply(Action::ApplyAlignment, &mut again, &mut e, &mut st);
        assert_eq!(serde_json::to_string(&again).unwrap(), before);
        assert!(matches!(st.align.status, Status::Solved(_)));
    }

    #[test]
    fn a_display_can_be_made_to_show_part_of_another_and_the_wizard_sets_up_a_pair() {
        let (mut show, mut e, mut st) = running();
        let a = show.outputs[0].id;
        let b = show.add_display();
        apply(Action::ShowPartOf(b, Some(a)), &mut show, &mut e, &mut st);
        let part = show.part_of(b).expect("b shows part of a");
        assert_eq!(part.display, a);
        // The picture it takes a part of is given a size bigger than a monitor.
        assert_eq!(show.output(a).unwrap().picture, Some((3840, 1080)));
        assert!(show.is_shared(a));
        // And back to its own picture.
        apply(Action::ShowPartOf(b, None), &mut show, &mut e, &mut st);
        assert!(show.part_of(b).is_none());

        let before = show.outputs.len();
        apply(Action::AddBlendedPair, &mut show, &mut e, &mut st);
        assert_eq!(show.outputs.len(), before + 3);
        let wide = show
            .outputs
            .iter()
            .find(|o| o.name == "Wide picture")
            .unwrap();
        assert!(show.is_shared(wide.id));
    }

    #[test]
    fn arming_from_the_ui_and_over_osc() {
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        let idx = |show: &Show| show.cue_index(d).unwrap();
        // The A key's action flips the selected cue.
        st.selected = Some(d);
        apply(Action::ToggleArmed, &mut show, &mut e, &mut st);
        assert!(!show.cues[idx(&show)].armed);
        apply(Action::ToggleArmed, &mut show, &mut e, &mut st);
        assert!(show.cues[idx(&show)].armed);
        // OSC/MIDI-style commands, by cue number.
        run_remote(Command::Disarm("4".into()), &mut show, &mut e, &mut st);
        assert!(!show.cues[idx(&show)].armed);
        run_remote(Command::Fire("4".into()), &mut show, &mut e, &mut st);
        assert!(!is_playing(&e, d), "a disarmed cue won't fire");
        run_remote(Command::Arm("4".into()), &mut show, &mut e, &mut st);
        run_remote(Command::Fire("4".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        // SetArmed, as from the context menu and inspector.
        apply(Action::SetArmed(d, false), &mut show, &mut e, &mut st);
        assert!(!show.cues[idx(&show)].armed);
    }

    // ----- Hotkeys, MIDI notes and the cart -------------------------------------

    #[test]
    fn only_free_keys_can_be_hotkeys() {
        for k in [Key::Q, Key::Z, Key::Num0, Key::Num7, Key::F1, Key::F12] {
            assert!(hotkey_allowed(k), "{k:?}");
        }
        for k in [
            Key::Space,
            Key::Escape,
            Key::P,
            Key::A,
            Key::ArrowUp,
            Key::Delete,
            Key::Enter,
            Key::Tab,
            Key::F13,
        ] {
            assert!(!hotkey_allowed(k), "{k:?}");
        }
    }

    #[test]
    fn a_hotkey_fires_its_cue_and_other_keys_still_work() {
        use egui::Modifiers as M;
        let (mut show, _, st) = running();
        let d = number(&show, "4");
        show.set_hotkey(d, Some("Q".into()));
        let a = keys_with(&show, &st, &[(Key::Q, M::NONE)]);
        assert!(
            matches!(a[..], [Action::FireCue(id)] if id == d),
            "{}",
            a.len()
        );
        // Shift doesn't matter; Ctrl does (Ctrl+Q is Quit, which asks first).
        let a = keys_with(&show, &st, &[(Key::Q, M::SHIFT)]);
        assert!(matches!(a[..], [Action::FireCue(id)] if id == d));
        assert!(matches!(
            keys_with(&show, &st, &[(Key::Q, M::COMMAND)])[..],
            [Action::Quit]
        ));
        // Unbound keys do nothing, and the transport keys are untouched.
        assert!(keys_with(&show, &st, &[(Key::W, M::NONE)]).is_empty());
        let a = keys_with(&show, &st, &[(Key::Space, M::NONE)]);
        assert!(matches!(a[..], [Action::Space(None)]));
        // 0 is GO, unless a cue has it as its hotkey.
        let a = keys_with(&show, &st, &[(Key::Num0, M::NONE)]);
        assert!(matches!(a[..], [Action::Go]));
        show.set_hotkey(d, Some("0".into()));
        let a = keys_with(&show, &st, &[(Key::Num0, M::NONE)]);
        assert!(matches!(a[..], [Action::FireCue(id)] if id == d));
    }

    #[test]
    fn typing_in_a_text_box_space_and_0_do_nothing() {
        let ctx = egui::Context::default();
        let (show, st) = (Show::default(), UiState::default());
        let mut text = String::new();
        let id = egui::Id::new("a text box");
        let mut actions = Vec::new();
        for n in 0..3 {
            let events = if n == 2 {
                [Key::Space, Key::Num0]
                    .into_iter()
                    .map(|key| Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Default::default(),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(1.0 + n as f64 * 0.03),
                events,
                ..Default::default()
            };
            actions.clear();
            let mut out = ctx.run_ui(input, |ui| {
                keyboard(ui.ctx(), &show, &st, &mut actions);
                let r = ui.add(egui::TextEdit::singleline(&mut text).id(id));
                if n == 0 {
                    r.request_focus();
                }
            });
            out.textures_delta.clear();
        }
        assert!(ctx.egui_wants_keyboard_input());
        assert!(actions.is_empty(), "{}", actions.len());
    }

    #[test]
    fn hotkeys_fire_without_moving_the_playhead() {
        use egui::Modifiers as M;
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        show.set_hotkey(d, Some("F2".into()));
        for a in keys_with(&show, &st, &[(Key::F2, M::NONE)]) {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert!(is_playing(&e, d));
        assert_eq!(e.playhead, Some(show.cues[0].id));
    }

    #[test]
    fn an_output_windows_keys_fire_hotkeys_first_as_the_main_window_does() {
        use egui::Modifiers as M;
        for show_mode in [false, true] {
            let what = format!("show mode {show_mode}");
            let (mut show, mut e, mut st) = running();
            st.show_mode = show_mode;
            let first = show.cues[0].id;
            let d = number(&show, "4");
            assert_ne!(d, first);
            show.set_hotkey(d, Some("Q".into()));
            // Its hotkey fires the cue, the playhead staying where it is.
            assert!(output_key(Key::Q, M::NONE, &mut show, &mut e, &mut st));
            assert!(is_playing(&e, d), "{what}");
            assert_eq!(e.playhead, Some(first), "{what}");
            // Shift doesn't matter; Ctrl/Cmd and Alt do, as in the main window.
            e.stop_all(0.0);
            assert!(!output_key(Key::Q, M::COMMAND, &mut show, &mut e, &mut st));
            assert!(!output_key(Key::Q, M::ALT, &mut show, &mut e, &mut st));
            assert!(!is_playing(&e, d), "{what}");
            assert!(output_key(Key::Q, M::SHIFT, &mut show, &mut e, &mut st));
            assert!(is_playing(&e, d), "{what}");
            e.stop_all(0.0);
            // Without a hotkey, 0 is GO.
            assert!(output_key(Key::Num0, M::NONE, &mut show, &mut e, &mut st));
            assert!(is_playing(&e, first), "{what}: GO");
            e.stop_all(0.0);
            e.playhead = Some(first);
            // A cue on 0 beats GO there.
            show.set_hotkey(d, Some("0".into()));
            assert!(output_key(Key::Num0, M::NONE, &mut show, &mut e, &mut st));
            assert!(is_playing(&e, d), "{what}: the hotkey");
            assert!(!is_playing(&e, first), "{what}: not GO");
            assert_eq!(e.playhead, Some(first), "{what}");
            // The two windows agree, key for key.
            for (key, mods) in [
                (Key::Num0, M::NONE),
                (Key::Num0, M::COMMAND),
                (Key::W, M::NONE),
            ] {
                let main = keys_with(&show, &st, &[(key, mods)]);
                let fires = matches!(main[..], [Action::FireCue(id)] if id == d);
                assert_eq!(
                    hotkey_cue(&show, &st, key, mods).is_some(),
                    fires,
                    "{what}: {key:?}"
                );
            }
            // An unbound key does nothing; the arrows are the remote's only in show mode.
            assert!(!output_key(Key::W, M::NONE, &mut show, &mut e, &mut st));
            assert_eq!(
                output_key(Key::ArrowRight, M::NONE, &mut show, &mut e, &mut st),
                show_mode,
                "{what}"
            );
        }
        // While a hotkey is being learned, the output window's keys fire no cue.
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        show.set_hotkey(d, Some("Q".into()));
        st.capture_hotkey = Some(d);
        assert!(!output_key(Key::Q, M::NONE, &mut show, &mut e, &mut st));
        assert!(!is_playing(&e, d));
    }

    #[test]
    fn test_mode_opens_on_the_test_last_chosen_on_this_computer() {
        use crate::testmode::Level;
        use crate::testmode::choice::Parts;
        let (mut show, mut e, mut st) = running();
        assert_eq!(st.test.level, Level::Short);
        assert_eq!(st.test.parts, Parts::default());
        let ticks = Parts {
            cue_list: false,
            timeline: true,
            network: true,
            ceiling: false,
        };
        st.prefs.test_pick = crate::prefs::TestPick {
            level: Level::Long,
            parts: ticks,
        };
        apply(Action::ToggleTestMode, &mut show, &mut e, &mut st);
        assert!(st.test.open);
        assert_eq!((st.test.level, st.test.parts), (Level::Long, ticks));
        apply(Action::ToggleTestMode, &mut show, &mut e, &mut st);
        // Another choice made meanwhile is the one chosen on opening again.
        st.prefs.test_pick.level = Level::Medium;
        apply(Action::ToggleTestMode, &mut show, &mut e, &mut st);
        assert_eq!(st.test.level, Level::Medium);
    }

    #[test]
    fn capturing_a_hotkey_takes_the_next_allowed_key() {
        use egui::Modifiers as M;
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        let other = number(&show, "1");
        show.set_hotkey(other, Some("Q".into()));
        apply(Action::CaptureHotkey(Some(d)), &mut show, &mut e, &mut st);
        assert_eq!(st.capture_hotkey, Some(d));
        // While waiting, Space and Esc don't GO or panic; a key that
        // can't be a hotkey is ignored and the wait goes on.
        assert!(keys_with(&show, &st, &[(Key::Space, M::NONE)]).is_empty());
        assert!(keys_with(&show, &st, &[(Key::ArrowUp, M::NONE)]).is_empty());
        // A usable key becomes the hotkey, and takes it from the cue that had it.
        let a = keys_with(&show, &st, &[(Key::Q, M::NONE)]);
        assert_eq!(a.len(), 1);
        for a in a {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert_eq!(st.capture_hotkey, None);
        assert_eq!(show.cue(d).unwrap().hotkey.as_deref(), Some("Q"));
        assert_eq!(show.cue(other).unwrap().hotkey, None);
        // Esc cancels the wait without panicking.
        st.capture_hotkey = Some(d);
        let a = keys_with(&show, &st, &[(Key::Escape, M::NONE)]);
        assert!(matches!(a[..], [Action::CaptureHotkey(None)]));
    }

    #[test]
    fn panes_are_popped_out_docked_back_and_reset_through_actions() {
        let (mut show, mut e, mut st) = running();
        assert!(
            st.layout.is_open(crate::dock::PREVIEW)
                && !st.layout.is_popped_out(crate::dock::PREVIEW)
        );
        apply(
            Action::PopOut(crate::dock::PREVIEW),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.layout.is_popped_out(crate::dock::PREVIEW));
        apply(Action::TogglePane(Pane::Cart), &mut show, &mut e, &mut st);
        apply(Action::PopOut(Pane::Cart), &mut show, &mut e, &mut st);
        apply(
            Action::DockBack(crate::dock::PREVIEW),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.layout.is_docked(crate::dock::PREVIEW));
        apply(Action::ResetLayout, &mut show, &mut e, &mut st);
        assert!(st.layout.popouts.is_empty() && !st.layout.is_open(Pane::Cart));
    }

    #[test]
    fn the_controls_draw_again_after_a_panic_part_way_through_a_frame() {
        let (mut show, mut e, mut st) = running();
        st.selected = show.cues.first().map(|c| c.id);
        st.show_about = true;
        let input = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 800.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(input(), |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        // A panic deep inside the frame, as the main loop lives through it.
        let fell = crate::crash::catch_expected(|| {
            ctx.run_ui(input(), |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label("half a frame");
                        panic!("a widget fell over");
                    });
                });
            })
        });
        assert!(fell.is_err());
        st.after_panic();
        assert_eq!(st.selected, None, "what was open is let go of");
        assert!(!st.show_about);
        // The same context draws the next frame, and the one after.
        for _ in 0..2 {
            let mut out = ctx.run_ui(input(), |ui| draw(ui, &mut show, &mut e, &mut st));
            out.textures_delta.clear();
            assert!(out.shapes.len() > 50);
        }
    }

    /// A show handed over by a second copy of NewQ (`App::take_handoffs`) is
    /// opened on the next frame, as File ▸ Open does.
    #[test]
    fn a_show_handed_over_by_a_second_newq_is_opened() {
        let (mut show, mut e, mut st) = running();
        let path = std::env::temp_dir().join(format!(
            "newq-handed-{}-{}.newq",
            std::process::id(),
            crate::net::node::random_u64()
        ));
        let mut other = Show::default();
        let mut c = other.make_cue(CueType::Wait, None, 0);
        c.name = "Handed over".into();
        other.cues.push(c);
        other.save(&path).unwrap();
        // Unchanged since it was loaded: no question.
        st.saved_json = serde_json::to_string(&show).ok();
        st.handed_show = Some(path.clone());
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 800.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(input, |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(st.handed_show.is_none());
        assert_eq!(st.show_path.as_deref(), Some(path.as_path()));
        assert!(show.cues.iter().any(|c| c.name == "Handed over"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_main_window_and_every_popped_out_pane_draw() {
        let (mut show, mut e, mut st) = running();
        let input = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 800.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(input(), |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(out.shapes.len() > 50);
        for pane in Pane::ALL {
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(input(), |ui| {
                draw_popout(ui, pane, &mut show, &mut e, &mut st)
            });
            out.textures_delta.clear();
            assert!(
                out.shapes.len() > 3,
                "{pane:?} draws in a window of its own"
            );
        }
    }

    #[test]
    fn ctrl_click_on_the_preview_adds_a_mesh_point_there() {
        let mut mesh = Mesh::from_pin(3, 3, |u, v| [u, v]);
        let sel = Cell::new(None);
        let id = OutputId(1);
        let screen = Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 300.0));
        let ctx = egui::Context::default();
        let click = |ctrl: bool, at: Pos2| {
            let modifiers = egui::Modifiers {
                ctrl,
                command: ctrl,
                ..Default::default()
            };
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            };
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 600.0))),
                time: Some(1.0),
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::PointerMoved(at),
                    button(true),
                    button(false),
                ],
                ..Default::default()
            }
        };
        let run = |input: RawInput, mesh: &mut Mesh| {
            let mut out = ctx.run_ui(input, |ui| mesh_handles(ui, screen, id, mesh, &sel));
            out.textures_delta.clear();
        };
        // A plain click on the picture adds nothing.
        run(click(false, pos2(180.0, 330.0)), &mut mesh);
        assert_eq!((mesh.cols(), mesh.rows()), (3, 3));
        // A Ctrl-click does, at the spot clicked, and selects it.
        run(click(true, pos2(180.0, 330.0)), &mut mesh);
        assert_eq!((mesh.cols(), mesh.rows()), (4, 4));
        let k = sel
            .get()
            .and_then(|s| s.corner)
            .expect("the new point is selected");
        let p = mesh.points[k];
        assert!(
            (p[0] - 0.2).abs() < 0.005 && (p[1] - 0.7667).abs() < 0.005,
            "{p:?}"
        );
    }

    #[test]
    fn a_slide_show_is_made_edited_reordered_and_drawn() {
        let (mut show, mut e, mut st) = running();
        let files: Vec<PathBuf> = ["b.png", "a.png", "c.png"]
            .iter()
            .map(PathBuf::from)
            .collect();
        apply(Action::AddSlides(None, files), &mut show, &mut e, &mut st);
        let g = st.selected.unwrap();
        let ids: Vec<CueId> = show.children(g).iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), 3);
        // Chosen files are put in name order.
        assert_eq!(show.cue(ids[0]).unwrap().name, "a");
        apply(
            Action::SetSlide(ids[1], SlideField::Duration, Some(9.0)),
            &mut show,
            &mut e,
            &mut st,
        );
        let m = show.cue(ids[1]).unwrap().kind.media().unwrap().clone();
        assert_eq!(m.slide_duration, Some(9.0));
        assert_eq!(show.cue(ids[2]).unwrap().pre_wait, 6.0 + 1.0 + 9.0);
        // Down one place: the order and the timing follow.
        apply(Action::MoveSlide(ids[1], 1), &mut show, &mut e, &mut st);
        let order: Vec<CueId> = show.children(g).iter().map(|c| c.id).collect();
        assert_eq!(order, vec![ids[0], ids[2], ids[1]]);
        assert_eq!(show.cue(ids[1]).unwrap().pre_wait, 12.0);
        // The ends stay where they are.
        apply(Action::MoveSlide(ids[1], 1), &mut show, &mut e, &mut st);
        assert_eq!(show.children(g).len(), 3);
        assert_eq!(show.children(g)[2].id, ids[1]);
        // Back to the show's own time.
        apply(
            Action::SetSlide(ids[1], SlideField::Duration, None),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(
            show.cue(ids[1])
                .unwrap()
                .kind
                .media()
                .unwrap()
                .slide_duration,
            None
        );
        // The inspector draws with the slide show selected.
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 800.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(out.shapes.len() > 100);
        apply(Action::RemoveSlide(ids[0]), &mut show, &mut e, &mut st);
        assert_eq!(show.children(g).len(), 2);
        assert_eq!(show.children(g)[0].pre_wait, 0.0);
    }

    #[test]
    fn the_effects_section_draws_and_keyframes_are_added_and_removed_in_the_lane() {
        let (mut show, mut e, mut st) = running();
        let cue = show.make_cue(CueType::Video, Some("a.mp4".into()), show.cues.len());
        let id = cue.id;
        show.cues.push(cue);
        st.selected = Some(id);
        {
            let m = show.cue_mut(id).unwrap().kind.media_mut().unwrap();
            let mut blur = Effect::new(EffectKind::Blur);
            blur.p[0].set_key(0.0, 0.0);
            blur.p[0].set_key(4.0, 30.0);
            m.effects = vec![
                blur,
                Effect::new(EffectKind::Vignette),
                Effect::new(EffectKind::Reverb),
                Effect::new(EffectKind::Compressor),
            ];
        }
        let ctx = egui::Context::default();
        let run = |show: &mut Show, e: &mut Engine, st: &mut UiState, input: RawInput| {
            let mut out = ctx.run_ui(input, |ui| draw(ui, show, e, st));
            out.textures_delta.clear();
        };
        let size = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 1400.0))),
            time: Some(1.0),
            ..Default::default()
        };
        run(&mut show, &mut e, &mut st, size.clone());
        // Open the section and draw again: nothing breaks with every kind in it.
        let mut again = size.clone();
        again.time = Some(2.0);
        run(&mut show, &mut e, &mut st, again);
        // The animated number is still animated; the plain ones are as added.
        let m = show.cue(id).unwrap().kind.media().unwrap();
        assert!(m.effects[0].p[0].is_animated());
        assert!(!m.effects[1].p[0].is_animated());
        assert_eq!(m.effects.len(), 4);
        // Round trip, and an old show has none.
        let json = serde_json::to_string(m).unwrap();
        let back: MediaCue = serde_json::from_str(&json).unwrap();
        assert_eq!(back.effects, m.effects);
        let mut plain = m.clone();
        plain.effects.clear();
        assert!(!serde_json::to_string(&plain).unwrap().contains("effects"));
    }

    #[test]
    fn a_control_cue_draws_and_is_added_from_the_menu_action() {
        let (mut show, mut e, mut st) = running();
        apply(Action::AddCue(CueType::Control), &mut show, &mut e, &mut st);
        let id = st.selected.unwrap();
        assert_eq!(show.cue(id).unwrap().kind.cue_type(), CueType::Control);
        let target = number(&show, "4");
        if let CueKind::Control(c) = &mut show.cue_mut(id).unwrap().kind {
            c.action = ControlAction::Pause;
            c.target = Some(target);
        }
        let label = cue_target_text(&show, show.cue(id).unwrap());
        assert!(label.starts_with("Pause » "), "{label}");
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 900.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(out.shapes.len() > 100);
    }

    #[test]
    fn a_timecode_cue_is_added_from_the_menu_and_draws() {
        let (mut show, mut e, mut st) = running();
        apply(
            Action::AddCue(CueType::Timecode),
            &mut show,
            &mut e,
            &mut st,
        );
        let id = st.selected.unwrap();
        assert_eq!(show.cue(id).unwrap().kind.cue_type(), CueType::Timecode);
        if let CueKind::Timecode(t) = &mut show.cue_mut(id).unwrap().kind {
            t.port = Some("Desk".into());
        }
        let label = cue_target_text(&show, show.cue(id).unwrap());
        assert_eq!(label, "Desk from 00:00:00:00 (25 fps)");
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 900.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(out.shapes.len() > 100);
    }

    #[test]
    fn remote_messages_can_name_cues_by_where_they_are_or_by_id() {
        let (mut show, mut e, mut st) = running();
        let a = show.make_cue(CueType::Wait, None, show.cues.len());
        let b = show.make_cue(CueType::Wait, None, show.cues.len() + 1);
        let (a_id, b_id) = (a.id, b.id);
        show.cues.push(a);
        show.cues.push(b);
        // By id, and by the one selected.
        run_remote(
            Command::Fire(format!("#{}", a_id.0)),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(is_playing(&e, a_id));
        st.selected = Some(b_id);
        run_remote(Command::Fire("selected".into()), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, b_id));
        // Every one playing at once: pause them all, resume them, stop them.
        run_remote(
            Command::PauseCue("active".into()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(e.active.iter().all(|x| x.hold));
        run_remote(
            Command::ResumeCue("active".into()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(e.active.iter().all(|x| !x.hold));
        run_remote(Command::Stop("active".into()), &mut show, &mut e, &mut st);
        run_for_ticks(&mut e, &show);
        assert!(!is_playing(&e, a_id) && !is_playing(&e, b_id));
        // Nothing playing: "active" is quietly nothing; a bad number is said.
        let before = e.messages.len();
        run_remote(Command::Stop("active".into()), &mut show, &mut e, &mut st);
        assert_eq!(e.messages.len(), before);
        run_remote(Command::Fire("nope".into()), &mut show, &mut e, &mut st);
        assert!(e.messages.back().unwrap().1.contains("numbered nope"));
        run_remote(
            Command::Fire("#99999999".into()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(
            e.messages
                .back()
                .unwrap()
                .1
                .contains("with the id 99999999")
        );
        // Reset: everything stops and the playhead goes back to the top.
        run_remote(Command::Fire("selected".into()), &mut show, &mut e, &mut st);
        e.playhead = Some(b_id);
        run_remote(Command::Reset, &mut show, &mut e, &mut st);
        assert_eq!(e.playhead, Some(show.cues[0].id));
        run_for_ticks(&mut e, &show);
        assert!(!e.is_active());
    }

    /// Let stopped cues be cleared away.
    fn run_for_ticks(e: &mut Engine, show: &Show) {
        for _ in 0..5 {
            e.tick(show, 0.01);
        }
    }

    #[test]
    fn the_timeline_editor_moves_cues_and_lays_out_the_ruler() {
        let (mut show, mut e, mut st) = running();
        let id = show.cues[0].id;
        apply(Action::SetPreWait(id, 2.5), &mut show, &mut e, &mut st);
        assert_eq!(show.cues[0].pre_wait, 2.5);
        for bad in [-3.0, f64::NAN] {
            apply(Action::SetPreWait(id, bad), &mut show, &mut e, &mut st);
            assert_eq!(show.cues[0].pre_wait, 0.0);
        }
        // Locked, it is refused like any edit.
        apply(Action::ToggleShowMode, &mut show, &mut e, &mut st);
        apply(Action::SetPreWait(id, 4.0), &mut show, &mut e, &mut st);
        assert_eq!(show.cues[0].pre_wait, 0.0);

        // A drag of 100 px at 50 px/s is two seconds; it never goes before the start.
        assert_eq!(dragged_pre_wait(1.0, 100.0, 50.0), 3.0);
        assert_eq!(dragged_pre_wait(1.0, -500.0, 50.0), 0.0);
        assert_eq!(dragged_pre_wait(0.0, 1.0, 300.0), 0.0);
        assert_eq!(dragged_pre_wait(0.0, 7.0, 300.0), 0.02);
        // The ruler's marks are round numbers.
        assert_eq!(timeline_step(10.0, 10.0), 1.0);
        assert_eq!(timeline_step(60.0, 10.0), 10.0);
        assert_eq!(timeline_step(25.0, 10.0), 5.0);
        assert_eq!(timeline_step(0.0, 10.0), 0.001);
        // It covers the last bar to its end, and shows an open one.
        let row = |pre_wait, duration| TimelineRow {
            id,
            label: String::new(),
            pre_wait,
            duration,
            armed: true,
            colour: None,
        };
        assert!((timeline_span(&[row(2.0, Some(8.0))]) - 11.0).abs() < 1e-9);
        assert!((timeline_span(&[row(1.0, None)]) - 4.4).abs() < 1e-9);
        assert_eq!(timeline_span(&[]), 1.0);
    }

    #[test]
    fn only_a_timeline_group_has_a_timeline() {
        let (mut show, mut e, _st) = running();
        let g = show.make_cue(CueType::Group, None, 0);
        let gid = g.id;
        show.cues.push(g);
        let mut child = show.make_cue(CueType::Wait, None, 0);
        child.parent = Some(gid);
        child.pre_wait = 1.5;
        let cid = child.id;
        show.cues.push(child);
        let gi = show.cue_index(gid).unwrap();
        let rows = timeline_rows(&show, gi, &mut e).expect("a timeline group");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].id, rows[0].pre_wait), (cid, 1.5));
        assert!(rows[0].duration.is_some(), "a wait has its length");
        // A playlist is in order, and a plain cue is no group.
        if let CueKind::Group(g) = &mut show.cues[gi].kind {
            g.mode = GroupMode::Playlist;
        }
        assert!(timeline_rows(&show, gi, &mut e).is_none());
        assert!(timeline_rows(&show, 0, &mut e).is_none());
    }

    #[test]
    fn cue_lists_are_added_worked_and_removed_from_the_ui() {
        let (mut show, mut e, mut st) = running();
        let n = show.cues.len();
        apply(Action::AddList, &mut show, &mut e, &mut st);
        let other = e.active_list;
        assert_ne!(other, 0, "the new list is the one being worked");
        assert_eq!(show.lists.len(), 1);
        // A cue added now goes in it, not at the end of the main list.
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), n + 1);
        let new = show.cues.last().unwrap();
        assert_eq!(new.list, other);
        let id = new.id;
        assert_eq!(st.selected, Some(id));
        // Back to the main list: a cue added there stays in the main list.
        apply(Action::SelectList(0), &mut show, &mut e, &mut st);
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        assert_eq!(show.cues.iter().filter(|c| c.list == 0).count(), n + 1);
        assert_eq!(show.cues.last().unwrap().id, id);
        // Selecting a cue of the other list brings its list up.
        apply(Action::Select(id), &mut show, &mut e, &mut st);
        assert_eq!(e.active_list, other);
        // Move a cue across.
        let first = show.cues[0].id;
        apply(Action::MoveToList(first, other), &mut show, &mut e, &mut st);
        assert_eq!(show.cue(first).unwrap().list, other);
        // Rename, then remove: its cues go and the main list is back.
        apply(
            Action::RenameList(other, "Video".into()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.list_name(other), "Video");
        apply(
            Action::RenameList(0, "House".into()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.list_name(0), "House");
        apply(Action::RemoveList(other), &mut show, &mut e, &mut st);
        assert!(show.lists.is_empty() && show.cue(id).is_none() && show.cue(first).is_none());
        assert_eq!(e.active_list, 0);
        assert!(st.selected.is_none_or(|s| show.cue(s).is_some()));
        // GO on a list that doesn't exist does nothing.
        apply(Action::GoList(9), &mut show, &mut e, &mut st);
        // Deleting a list stops only what it was playing.
        let main_cue = show.cues[0].id;
        e.fire(&show, main_cue);
        apply(Action::AddList, &mut show, &mut e, &mut st);
        let list = e.active_list;
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        let other_cue = show.cues.iter().find(|c| c.list == list).unwrap().id;
        e.fire(&show, other_cue);
        apply(Action::RemoveList(list), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, main_cue) && !is_playing(&e, other_cue));
    }

    #[test]
    fn osc_and_the_web_page_work_on_the_cue_list_being_worked() {
        let (mut show, mut e, mut st) = running();
        apply(Action::AddList, &mut show, &mut e, &mut st);
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        apply(Action::SelectList(0), &mut show, &mut e, &mut st);
        // The page lists the cues of the list being worked.
        let main = crate::web::snapshot_json(&show, &mut e);
        let v: serde_json::Value = serde_json::from_str(&main).unwrap();
        assert_eq!(
            v["cues"].as_array().unwrap().len(),
            show.list_range(0).len()
        );
        // /cuelist/2/go goes on the second list (the tabs count from 1).
        run_remote(Command::GoList(2), &mut show, &mut e, &mut st);
        let second = show.cues.last().unwrap().id;
        assert!(is_playing(&e, second));
        assert_eq!(e.active_list, 0);
        run_remote(Command::SelectList(2), &mut show, &mut e, &mut st);
        assert_ne!(e.active_list, 0);
        run_remote(Command::SelectList(1), &mut show, &mut e, &mut st);
        assert_eq!(e.active_list, 0);
    }

    #[test]
    fn a_remote_timeline_command_and_show_control_act_on_the_timeline_they_name() {
        use crate::engine::RunState;
        use crate::remote::{TimelineDo, fixtures, parse_midi};
        let (mut show, l, g) = fixtures::show();
        let mut e = fixtures::engine(&show);
        let mut st = UiState::default();
        let k = TimelineKey::List(l);
        let tl = |does| Command::Timeline {
            timeline: "Act_1".into(),
            does,
        };
        run_remote(tl(TimelineDo::Run(None)), &mut show, &mut e, &mut st);
        assert_eq!(e.timeline(&show, k).state, RunState::Running);
        run_remote(tl(TimelineDo::Pause), &mut show, &mut e, &mut st);
        assert!(matches!(
            e.timeline(&show, k).state,
            RunState::Paused { .. }
        ));
        run_remote(tl(TimelineDo::Stop(Some(0.0))), &mut show, &mut e, &mut st);
        assert_eq!(e.timeline(&show, k).state, RunState::Stopped);
        // MIDI Show Control: GO with the group's number fires it; at its pause
        // RESUME with its number goes on (as /cue/5/resume does).
        let gk = TimelineKey::Group(g);
        let msc = |command: u8| vec![0xF0, 0x7F, 0x7F, 0x02, 0x01, command, b'5', 0xF7];
        for c in parse_midi(&msc(0x01), None) {
            run_remote(c, &mut show, &mut e, &mut st);
        }
        fixtures::run_while(&mut e, &show, gk, 0.05, |e| {
            !matches!(e.timeline(&show, gk).state, RunState::Paused { .. })
        });
        for c in parse_midi(&msc(0x03), None) {
            run_remote(c, &mut show, &mut e, &mut st);
        }
        assert_eq!(e.timeline(&show, gk).state, RunState::Running);
    }

    #[test]
    fn a_video_can_be_converted_to_hap_in_the_background() {
        let Some((ff, src)) = crate::media::test_media_with_hap("testsrc_10s.mp4") else {
            return;
        };
        let dir = std::env::temp_dir().join("newq_test_ui_convert");
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("clip.mp4");
        let ok = ff
            .command()
            .args(["-y", "-t", "1", "-i"])
            .arg(&src)
            .args(["-c", "copy"])
            .arg(&input)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let mut show = Show::default();
        let c = show.make_cue(CueType::Video, Some(input.clone()), 0);
        let id = c.id;
        show.cues.push(c);
        let mut e = Engine::for_tests();
        e.ff = Some(ff.clone());
        let mut st = UiState {
            show_mode: true,
            ..Default::default()
        };
        // Show mode refuses it; edit mode starts it, once.
        apply(
            Action::ConvertToHap(id, HapKind::Hap),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.conversions.is_empty());
        st.show_mode = false;
        apply(
            Action::ConvertToHap(id, HapKind::Hap),
            &mut show,
            &mut e,
            &mut st,
        );
        apply(
            Action::ConvertToHap(id, HapKind::Hap),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(st.conversions.len(), 1);
        assert!(e.messages.back().unwrap().1.contains("already"));
        let (_, rx) = st.conversions.pop().unwrap();
        let path = rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap()
            .unwrap();
        assert!(path.ends_with("clip_hap.mov"));
        assert_eq!(ff.probe(&path).unwrap().video.unwrap().codec, "hap");
        // The finished copy replaces the cue's file.
        apply(
            Action::SetCueFile(id, path.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.cue(id).unwrap().kind.media().unwrap().file, path);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn show_mode_refuses_edits_but_still_runs() {
        let (mut show, mut e, mut st) = running();
        let n = show.cues.len();
        let id = show.cues[0].id;
        apply(Action::ToggleShowMode, &mut show, &mut e, &mut st);
        assert!(st.show_mode);
        // Edits are turned away, with a word about why.
        for a in [
            Action::AddCue(CueType::Wait),
            Action::Delete,
            Action::Duplicate,
            Action::Move(1),
            Action::SetColor(id, Some(CueColor::Red)),
            Action::Renumber,
            Action::Undo,
            Action::New,
            Action::Open,
            Action::OpenShowFile("x.newq".into(), false),
            Action::SetArmed(id, false),
            Action::ToggleArmed,
        ] {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert!(show.cues[0].armed, "arming is an edit too");
        assert_eq!(show.cues.len(), n);
        assert!(show.cues[0].color.is_none());
        assert!(e.messages.back().unwrap().1.contains("Show mode"));
        // Running the show is not editing it.
        apply(Action::Select(id), &mut show, &mut e, &mut st);
        apply(Action::Go, &mut show, &mut e, &mut st);
        assert!(e.is_active() || e.playhead != Some(id));
        apply(Action::Panic, &mut show, &mut e, &mut st);
        // Out of show mode takes a second step: it asks first.
        apply(Action::ToggleShowMode, &mut show, &mut e, &mut st);
        assert!(st.show_mode && st.confirm_edit_mode);
        apply(Action::SetShowMode(false), &mut show, &mut e, &mut st);
        assert!(!st.show_mode && !st.confirm_edit_mode);
        // In edit mode the same edits go through.
        apply(
            Action::SetColor(id, Some(CueColor::Red)),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.cues[0].color, Some(CueColor::Red));
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), n + 1);
        apply(Action::Renumber, &mut show, &mut e, &mut st);
        assert_eq!(show.cues[0].number, "1");
        // The mode is kept for this computer.
        let dir = std::env::temp_dir().join("newq_test_mode");
        st.layout_dir = Some(dir.clone());
        apply(Action::SetShowMode(true), &mut show, &mut e, &mut st);
        assert!(crate::prefs::Prefs::load(&dir).show_mode);
        apply(Action::SetShowMode(false), &mut show, &mut e, &mut st);
        assert!(!crate::prefs::Prefs::load(&dir).show_mode);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_list_can_be_searched_and_escape_in_the_search_is_not_a_panic() {
        let (mut show, mut e, mut st) = running();
        st.cue_filter = "blackout".into();
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 900.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(ui, &mut show, &mut e, &mut st));
        out.textures_delta.clear();
        assert!(out.shapes.len() > 50);
        // With the search box in use, Esc is for clearing it.
        st.finding = true;
        let esc = |pressed| Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![esc(true), esc(false)],
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| keyboard(ui.ctx(), &show, &st, &mut actions));
        out.textures_delta.clear();
        assert!(!actions.iter().any(|a| matches!(a, Action::Panic)));
        // Otherwise it is the panic key as ever.
        st.finding = false;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![esc(true), esc(false)],
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| keyboard(ui.ctx(), &show, &st, &mut actions));
        out.textures_delta.clear();
        assert!(actions.iter().any(|a| matches!(a, Action::Panic)));
    }

    #[test]
    fn cart_buttons_fire_and_stop_cues() {
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        apply(Action::TogglePane(Pane::Cart), &mut show, &mut e, &mut st);
        assert!(st.layout.is_open(Pane::Cart));
        apply(Action::FireCue(d), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        apply(Action::StopCue(d), &mut show, &mut e, &mut st);
        assert!(!is_playing(&e, d));
        // A disarmed cue is not fired by its button either.
        let i = show.cue_index(d).unwrap();
        show.cues[i].armed = false;
        apply(Action::FireCue(d), &mut show, &mut e, &mut st);
        assert!(!is_playing(&e, d));
    }

    #[test]
    fn midi_notes_fire_the_bound_cue_or_the_cue_with_that_number() {
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        // Unbound: the note number is a cue number, as before.
        run_remote(Command::Note(4), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        run_remote(Command::StopAll, &mut show, &mut e, &mut st);
        // Bound: note 60 fires cue 4 whatever its number.
        apply(Action::SetMidiNote(d, Some(60)), &mut show, &mut e, &mut st);
        run_remote(Command::Note(60), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, d));
        // Binding wins over a cue whose number is the note.
        run_remote(Command::StopAll, &mut show, &mut e, &mut st);
        let a = number(&show, "1");
        apply(Action::SetMidiNote(a, Some(4)), &mut show, &mut e, &mut st);
        run_remote(Command::Note(4), &mut show, &mut e, &mut st);
        assert!(is_playing(&e, a) && !is_playing(&e, d));
        // Neither: logged, nothing plays.
        run_remote(Command::StopAll, &mut show, &mut e, &mut st);
        run_remote(Command::Note(99), &mut show, &mut e, &mut st);
        assert!(!e.is_active());
        assert!(e.messages.back().unwrap().1.contains("MIDI note 99"));
    }

    // ----- Undo and redo -----------------------------------------------------------

    /// Run what draw() does about history at the end of a frame.
    fn frame_end(show: &Show, st: &mut UiState, now: f64, acted: bool) {
        let json = serde_json::to_string(show).unwrap();
        if !st.history.started() {
            st.history.reset(json.clone());
        }
        track_history(st, &json, now, acted);
    }

    fn name_of(show: &Show, n: &str) -> String {
        show.cue(number(show, n)).unwrap().name.clone()
    }

    #[test]
    fn undo_and_redo_step_through_edits() {
        let (mut show, mut e, mut st) = running();
        frame_end(&show, &mut st, 0.0, false);
        let d = number(&show, "4");
        let original = name_of(&show, "4");
        // Typing a new name for a while is one step.
        let i = show.cue_index(d).unwrap();
        for (n, t) in [("S", 1.0), ("St", 1.1), ("Strike", 1.2)] {
            show.cues[i].name = n.into();
            frame_end(&show, &mut st, t, false);
        }
        frame_end(&show, &mut st, 3.0, false);
        show.cues[i].notes = "check the fly".into();
        frame_end(&show, &mut st, 4.0, false);
        frame_end(&show, &mut st, 6.0, false);

        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(show.cue(d).unwrap().notes, "");
        assert_eq!(name_of(&show, "4"), "Strike");
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(name_of(&show, "4"), original);
        assert!(!st.history.can_undo());
        apply(Action::Redo, &mut show, &mut e, &mut st);
        assert_eq!(name_of(&show, "4"), "Strike");
        apply(Action::Redo, &mut show, &mut e, &mut st);
        assert_eq!(show.cue(d).unwrap().notes, "check the fly");
        assert!(!st.history.can_redo());
        // Being undone and redone doesn't count as new edits.
        frame_end(&show, &mut st, 9.0, false);
        frame_end(&show, &mut st, 12.0, false);
        assert!(st.history.can_undo() && !st.history.can_redo());
    }

    #[test]
    fn structure_changes_undo_as_their_own_steps() {
        let (mut show, mut e, mut st) = running();
        frame_end(&show, &mut st, 0.0, false);
        let before = show.cues.len();
        // Two actions in quick succession are two steps, not one burst.
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        frame_end(&show, &mut st, 1.0, true);
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        frame_end(&show, &mut st, 1.05, true);
        assert_eq!(show.cues.len(), before + 2);
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before + 1);
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before);
        apply(Action::Redo, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), before + 1);
    }

    #[test]
    fn undo_leaves_playback_alone_and_keeps_the_selection_valid() {
        let (mut show, mut e, mut st) = running();
        frame_end(&show, &mut st, 0.0, false);
        let d = number(&show, "4");
        e.fire(&show, d);
        assert!(is_playing(&e, d));
        // Add a cue and select it, then undo the add.
        apply(Action::AddCue(CueType::Wait), &mut show, &mut e, &mut st);
        frame_end(&show, &mut st, 1.0, true);
        let added = st.selected.unwrap();
        assert!(show.cue(added).is_some());
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert!(show.cue(added).is_none());
        assert!(
            st.selected.is_none_or(|id| show.cue(id).is_some()),
            "the selection must not point at a cue that's gone"
        );
        assert!(e.playhead.is_none_or(|id| show.cue(id).is_some()));
        assert!(is_playing(&e, d), "what was playing keeps playing");
    }

    #[test]
    fn opening_or_creating_a_show_starts_a_fresh_history() {
        let (mut show, mut e, mut st) = running();
        frame_end(&show, &mut st, 0.0, false);
        show.cues[0].name = "Edited".into();
        frame_end(&show, &mut st, 1.0, false);
        frame_end(&show, &mut st, 3.0, false);
        assert!(st.history.can_undo());
        load_into(Show::default(), None, &mut show, &mut e, &mut st);
        assert!(!st.history.can_undo() && !st.history.can_redo());
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert!(show.cues.is_empty(), "undo can't reach into the old show");
    }

    /// A model file read for a new screen (*From a model file…*) whose
    /// answer comes after another show was opened adds no screen to it;
    /// one answered in the show it was asked in does.
    #[test]
    fn a_model_read_for_a_closed_show_adds_no_screen_to_the_next() {
        use crate::stage3d::{LengthUnit, SurfaceShape, UpAxis};
        let (mut show, mut e, mut st) = running();
        let read = || {
            let (tx, rx) = std::sync::mpsc::channel();
            let shape = SurfaceShape::Model {
                path: PathBuf::from("/shows/screen.glb"),
                object: None,
                units: LengthUnit::Metres,
                up: UpAxis::Y,
                bounds: [[-1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
                triangles: 2,
            };
            tx.send(Ok((shape, "Screen".to_string()))).unwrap();
            rx
        };
        // Asked for, then another show opened before it is taken.
        st.stage.imports.push((st.show_epoch, read()));
        load_into(Show::default(), None, &mut show, &mut e, &mut st);
        assert!(stage_edit::take_imports(&mut st).is_empty(), "dropped");
        assert!(st.stage.imports.is_empty(), "and forgotten");
        // A test's show put in meanwhile is another show too.
        st.stage.imports.push((st.show_epoch, read()));
        let stash = st.begin_test(&mut show, &mut e, Show::default());
        assert!(stage_edit::take_imports(&mut st).is_empty());
        st.end_test(&mut show, &mut e, stash);
        // Asked for and answered in the same show: the screen is added.
        st.stage.imports.push((st.show_epoch, read()));
        let before = show.stage3d.surfaces.len();
        let actions = stage_edit::take_imports(&mut st);
        assert!(
            matches!(
                &actions[..],
                [Action::Stage(stage_edit::StageEdit::ModelScreen { name, .. })] if name == "Screen"
            ),
            "the screen, once"
        );
        for a in actions {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert_eq!(show.stage3d.surfaces.len(), before + 1);
    }

    #[test]
    fn undo_redo_keys() {
        use egui::Modifiers as M;
        let st = UiState::default();
        assert!(matches!(
            keys(&st, &[(Key::Z, M::COMMAND)])[..],
            [Action::Undo]
        ));
        assert!(matches!(
            keys(&st, &[(Key::Y, M::COMMAND)])[..],
            [Action::Redo]
        ));
        assert!(matches!(
            keys(&st, &[(Key::Z, M::COMMAND | M::SHIFT)])[..],
            [Action::Redo]
        ));
        assert!(keys(&st, &[(Key::Z, M::NONE)]).is_empty());
    }

    #[test]
    fn ctrl_comma_opens_and_closes_the_settings() {
        use egui::Modifiers as M;
        let st = UiState::default();
        assert!(matches!(
            keys(&st, &[(Key::Comma, M::COMMAND)])[..],
            [Action::ToggleSettings]
        ));
        assert!(keys(&st, &[(Key::Comma, M::NONE)]).is_empty());
        let (mut show, mut e, mut st) = running();
        apply(Action::ToggleSettings, &mut show, &mut e, &mut st);
        assert!(st.settings_open());
        apply(Action::ToggleSettings, &mut show, &mut e, &mut st);
        assert!(!st.settings_open());
    }

    #[test]
    fn opening_a_page_remembers_it_and_closing_puts_away_what_was_being_edited() {
        let (mut show, mut e, mut st) = running();
        apply(
            Action::OpenSettings(SettingsPage::Audio),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.settings_open() && st.settings_page == SettingsPage::Audio);
        // Closing and toggling open again comes back to the same page.
        apply(Action::CloseSettings, &mut show, &mut e, &mut st);
        apply(Action::ToggleSettings, &mut show, &mut e, &mut st);
        assert_eq!(st.settings_page, SettingsPage::Audio);
        // A corner pin or area being edited has no button once the settings
        // are gone, so closing ends it.
        let id = show.outputs[0].id;
        st.geometry_edit = Some(id);
        st.area_edit = Some(id);
        apply(Action::CloseSettings, &mut show, &mut e, &mut st);
        assert!(st.geometry_edit.is_none() && st.area_edit.is_none());
    }

    #[test]
    fn the_settings_pages_are_grouped_once_each_with_names_and_blurbs() {
        let all = SettingsPage::ALL;
        assert_eq!(all.len(), 13);
        let mut labels: Vec<&str> = all.iter().map(|p| p.label()).collect();
        labels.sort();
        labels.dedup();
        assert_eq!(labels.len(), 13, "names are different");
        assert!(all.iter().all(|p| !p.blurb().is_empty()));
        // Each page is in exactly one group, and every group has pages, in
        // the order the sidebar lists them.
        for g in settings::SettingsGroup::ALL {
            assert!(all.iter().any(|p| p.group() == g), "{g:?} has pages");
        }
        let groups: Vec<_> = all.iter().map(|p| p.group()).collect();
        let mut seen = Vec::new();
        for g in groups {
            if seen.last() != Some(&g) {
                assert!(!seen.contains(&g), "{g:?} is in one run, not scattered");
                seen.push(g);
            }
        }
        assert_eq!(SettingsPage::default(), SettingsPage::Show);
        // The show's pages first, this computer's last, and the captions say
        // which is which.
        let first_here = all.iter().position(|p| !p.group().in_show()).unwrap();
        assert!(all[first_here..].iter().all(|p| !p.group().in_show()));
        assert_eq!(
            &all[first_here..],
            &[SettingsPage::Interface, SettingsPage::ThisComputer]
        );
        assert!(
            settings::SettingsGroup::Control
                .caption()
                .unwrap()
                .contains("saved in the show")
        );
        assert!(
            settings::SettingsGroup::Computer
                .caption()
                .unwrap()
                .contains("this computer")
        );
    }

    #[test]
    fn the_sidebar_badges_say_what_needs_attention_and_what_is_on() {
        use settings::page_badge;
        let mut show = Show::default();
        let mut st = UiState::default();
        // A new show: nothing needs attention.
        for page in [
            SettingsPage::Show,
            SettingsPage::Media,
            SettingsPage::Sync,
            SettingsPage::Interface,
            SettingsPage::ThisComputer,
        ] {
            assert!(page_badge(page, &show, &st).is_none(), "{page:?}");
        }
        // On battery: beside Power, on This computer, and nowhere else.
        st.on_battery = true;
        for page in SettingsPage::ALL {
            let b = page_badge(page, &show, &st).filter(|b| b.text.contains("battery"));
            assert_eq!(b.is_some(), page == SettingsPage::ThisComputer, "{page:?}");
        }
        st.on_battery = false;
        let d = show.outputs[0].id;
        assert_eq!(
            page_badge(SettingsPage::Displays, &show, &st).map(|b| b.text),
            Some("1".to_string())
        );
        // A display whose monitor is gone is flagged in red.
        st.display_states.insert(d, DisplayState::Missing);
        let b = page_badge(SettingsPage::Displays, &show, &st).unwrap();
        assert_eq!((b.text.as_str(), b.color), ("⚠", STOP_RED));
        // Sub displays and audio outputs are counted.
        assert!(page_badge(SettingsPage::SubDisplays, &show, &st).is_none());
        show.add_sub_display(d);
        assert_eq!(
            page_badge(SettingsPage::SubDisplays, &show, &st).map(|b| b.text),
            Some("1".to_string())
        );
        show.add_audio_output();
        assert_eq!(
            page_badge(SettingsPage::Audio, &show, &st).map(|b| b.text),
            Some("1".to_string())
        );
        // A delay marks Sync.
        show.sync.audio_ms = 40;
        assert_eq!(
            page_badge(SettingsPage::Sync, &show, &st).map(|b| b.text),
            Some("set".to_string())
        );
        // Remote control: nothing when off, then starting, listening, a problem.
        assert!(page_badge(SettingsPage::Osc, &show, &st).is_none());
        show.remote.osc = true;
        assert_eq!(
            page_badge(SettingsPage::Osc, &show, &st).map(|b| b.text),
            Some("…".to_string())
        );
        st.remote_status.osc_port = Some(53000);
        assert_eq!(
            page_badge(SettingsPage::Osc, &show, &st).map(|b| b.text),
            Some("on".to_string())
        );
        st.remote_status.osc_error = Some("in use".into());
        assert_eq!(
            page_badge(SettingsPage::Osc, &show, &st).map(|b| b.color),
            Some(STOP_RED)
        );
        // Files that can't be found are counted on Media.
        let mut c = show.make_cue(CueType::Video, Some(PathBuf::from("/nowhere/a.mp4")), 0);
        c.number = "1".into();
        show.cues.push(c);
        st.missing.insert(PathBuf::from("/nowhere/a.mp4"));
        let b = page_badge(SettingsPage::Media, &show, &st).unwrap();
        assert_eq!((b.text.as_str(), b.color), ("⚠ 1", STOP_RED));
    }

    #[test]
    fn every_settings_page_draws_with_a_realistic_show() {
        let (mut show, mut e, mut st) = running();
        let d = show.outputs[0].id;
        show.add_sub_display(d);
        show.add_audio_output();
        show.remote.osc = true;
        show.remote.midi = true;
        show.remote.mtc = true;
        show.remote.web = true;
        show.name = "Opening night".into();
        st.show_path = Some(PathBuf::from("/shows/opening.newq"));
        st.display_states.insert(d, DisplayState::Unassigned);
        let ctx = egui::Context::default();
        for page in SettingsPage::ALL {
            st.layout.open(Pane::Settings);
            st.settings_page = page;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 800.0))),
                time: Some(1.0),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                settings::settings_view(ui, &mut show, &mut e, &mut st, &mut actions)
            });
            out.textures_delta.clear();
            assert!(out.shapes.len() > 20, "{page:?} has something on it");
            assert!(actions.is_empty(), "{page:?} did nothing by itself");
        }
    }

    #[test]
    fn every_pointer_names_a_section_that_is_on_its_page() {
        let (mut show, mut e, mut st) = running();
        let ctx = egui::Context::default();
        let mut drawn: HashMap<SettingsPage, Vec<String>> = HashMap::new();
        for page in SettingsPage::ALL {
            st.layout.open(Pane::Settings);
            st.settings_page = page;
            ctx.data_mut(|d| d.remove::<Vec<String>>(egui::Id::new("settings_sections")));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100.0, 800.0))),
                time: Some(1.0),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                settings::settings_view(ui, &mut show, &mut e, &mut st, &mut actions)
            });
            out.textures_delta.clear();
            let seen = ctx
                .data(|d| d.get_temp::<Vec<String>>(egui::Id::new("settings_sections")))
                .unwrap_or_default();
            drawn.insert(page, seen);
        }
        for s in settings::SECTIONS {
            let heading = s.heading();
            assert!(
                drawn[&s.page].contains(&heading),
                "{heading:?} is not on {:?}: {:?}",
                s.page,
                drawn[&s.page]
            );
            for (page, seen) in &drawn {
                assert!(
                    *page == s.page || !seen.contains(&heading),
                    "{heading:?} is on {page:?} too"
                );
            }
        }
        // The words a pointer says.
        assert_eq!(settings::POWER.path(), "Settings ▸ This computer ▸ Power");
        assert_eq!(settings::LAYERS.path(), "Settings ▸ Show ▸ Layers");
        assert_eq!(settings::PREVIEWS.path(), "Settings ▸ Interface ▸ Previews");
        // This computer's pages say once that they are; their sections don't.
        assert_eq!(settings::POWER.heading(), "Power");
        // Every section kept on this computer is on one of its pages, and
        // every section of those pages is kept on this computer.
        for s in settings::SECTIONS {
            assert_eq!(s.this_computer, !s.page.group().in_show(), "{s:?}");
        }
        assert_eq!(
            settings_path(SettingsPage::Network, None),
            "Settings ▸ Show network"
        );
        assert_eq!(TEST_MODE_ITEM.path(), "Tools ▸ Test Mode");
        assert_eq!(settings::MEDIA_MANAGER_ITEM.path(), "Tools ▸ Media manager");
        assert_eq!(settings::STATISTICS_ITEM.path(), "Tools ▸ Statistics");
        assert_eq!(settings::TIMELINE_ITEM.path(), "Window ▸ Timeline");
        assert_eq!(
            settings::TIMELINE_OPENS_ITEM.path(),
            "Window ▸ Timeline opens"
        );
        assert_eq!(settings::CART_ITEM.path(), "Window ▸ Cart");
        assert_eq!(settings::CART_ITEM.label, Pane::Cart.title());
        assert_eq!(settings::KEYS_ITEM.path(), "Help ▸ Keyboard shortcuts");
    }

    #[test]
    fn the_show_page_edits_the_name_and_the_stop_all_fade() {
        let (mut show, mut e, mut st) = running();
        st.layout.open(Pane::Settings);
        st.settings_page = SettingsPage::Show;
        show.panic_fade = 2.5;
        show.name = "Before".into();
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            settings::settings_view(ui, &mut show, &mut e, &mut st, &mut actions)
        });
        out.textures_delta.clear();
        // Drawing changes neither.
        assert_eq!((show.name.as_str(), show.panic_fade), ("Before", 2.5));
    }

    #[test]
    fn a_restored_show_still_shows_unsaved_changes() {
        let (mut show, mut e, mut st) = running();
        st.set_saved(&show);
        frame_end(&show, &mut st, 0.0, false);
        show.cues[0].name = "Edited".into();
        frame_end(&show, &mut st, 1.0, false);
        frame_end(&show, &mut st, 3.0, false);
        // Undoing all the way back is the saved show again.
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(
            serde_json::to_string(&show).ok(),
            st.saved_json,
            "undo to the saved state matches what is on disk"
        );
    }

    #[test]
    fn remote_timecode_fires_cues_without_moving_the_playhead() {
        use crate::timecode::{Rate, Timecode};
        let (mut show, mut e, mut st) = running();
        let d = number(&show, "4");
        show.cue_mut(d).unwrap().timecode = Some(Timecode::new(0, 0, 2, 0));
        run_remote(
            Command::TimecodeLocate(Timecode::new(0, 0, 1, 20), Rate::Fps25),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(!is_playing(&e, d), "locating fires nothing");
        for f in [22, 24] {
            let t = Timecode::new(0, 0, 1, f);
            run_remote(
                Command::Timecode(t, Rate::Fps25),
                &mut show,
                &mut e,
                &mut st,
            );
        }
        assert!(!is_playing(&e, d));
        run_remote(
            Command::Timecode(Timecode::new(0, 0, 2, 1), Rate::Fps25),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(is_playing(&e, d));
        assert_eq!(e.playhead, Some(show.cues[0].id));
    }

    #[test]
    fn a_send_cue_is_listed_by_what_it_sends() {
        let mut show = Show::default();
        let c = show.make_cue(CueType::Send, None, 0);
        assert_eq!(cue_target_text(&show, &c), "OSC 127.0.0.1:53000 /go");
        assert_eq!(c.kind.cue_type().label(), "Send");
    }

    // ----- The media window ----------------------------------------------------------

    fn media_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("newq_ui_media_{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("new")).unwrap();
        std::fs::write(d.join("new/a.mp4"), "a").unwrap();
        std::fs::write(d.join("new/b.mp4"), "b").unwrap();
        d
    }

    fn video_cue(show: &mut Show, file: PathBuf) -> CueId {
        let c = show.make_cue(CueType::Video, Some(file), show.cues.len());
        let id = c.id;
        show.cues.push(c);
        id
    }

    fn file_of(show: &Show, id: CueId) -> PathBuf {
        show.cue(id)
            .unwrap()
            .kind
            .file_media()
            .unwrap()
            .file
            .clone()
    }

    /// Poll a folder search until it has finished.
    fn wait_for_folder_search(show: &mut Show, st: &mut UiState) {
        let ctx = egui::Context::default();
        let t0 = std::time::Instant::now();
        while st.folder_search.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the search never finished");
            std::thread::sleep(std::time::Duration::from_millis(10));
            poll_folder_search(&ctx, show, st);
        }
    }

    /// Draw the media window once (a click at `at`, if given): the words it
    /// shows, and the actions it asked for.
    fn media_frame(
        show: &Show,
        st: &mut UiState,
        ctx: &egui::Context,
        at: Option<Pos2>,
    ) -> (String, Vec<Action>) {
        media_frame_with(show, st, ctx, at, &mut crate::media::ProbeCache::default())
    }

    /// `media_frame` with what is known of the files (`ProbeCache::put`).
    fn media_frame_with(
        show: &Show,
        st: &mut UiState,
        ctx: &egui::Context,
        at: Option<Pos2>,
        probes: &mut crate::media::ProbeCache,
    ) -> (String, Vec<Action>) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0))),
            ..Default::default()
        };
        if let Some(at) = at {
            input.events.push(egui::Event::PointerMoved(at));
            for pressed in [true, false] {
                input.events.push(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
            }
        }
        let mut actions = Vec::new();
        let mut o = ctx.run_ui(input, |ui| {
            media_window(ui.ctx(), show, probes, None, st, &mut actions)
        });
        o.textures_delta.clear();
        let words = o
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        (words, actions)
    }

    /// What FFprobe would say of a picture: `codec`, `bits`, a still or not.
    fn picture_info(codec: &str, bits: u8, still: bool) -> crate::media::ffmpeg::MediaInfo {
        crate::media::ffmpeg::MediaInfo {
            duration: (!still).then_some(10.0),
            video: Some(crate::media::ffmpeg::VideoInfo {
                width: 1920,
                height: 1080,
                fps: 25.0,
                matrix: crate::media::ffmpeg::ColorMatrix::Bt709,
                has_alpha: codec == "notchlc",
                bits,
                codec: codec.into(),
                coded: (1920, 1080),
                interlaced: false,
                sequence: None,
                pix_fmt: String::new(),
            }),
            has_audio: false,
            audio_channels: 0,
            is_still: still,
        }
    }

    /// The Media manager's row names a film's codec once it is read
    /// ("NotchLC · 12-bit"), and not a still's, an image sequence's or a
    /// missing file's.
    #[test]
    fn the_media_manager_names_a_films_codec_and_nothing_elses() {
        let d = std::env::temp_dir().join(format!("newq_media_coding_{}", std::process::id()));
        let mut show = Show::default();
        let film = d.join("render.mov");
        let still = d.join("logo.png");
        let frames = d.join("shot_0001.tif");
        let gone = d.join("gone.mov");
        video_cue(&mut show, film.clone());
        let c = show.make_cue(CueType::Image, Some(still.clone()), show.cues.len());
        show.cues.push(c);
        let seq = video_cue(&mut show, frames.clone());
        show.cue_mut(seq)
            .unwrap()
            .kind
            .media_mut()
            .unwrap()
            .sequence = Some(crate::show::ImageSequence {
            start: 1,
            count: 3,
            fps: 25.0,
        });
        video_cue(&mut show, gone.clone());
        let mut probes = crate::media::ProbeCache::default();
        probes.put(&film, picture_info("notchlc", 12, false));
        probes.put(&still, picture_info("png", 8, true));
        probes.put(&frames, picture_info("tiff", 16, false));
        probes.put(&gone, picture_info("prores", 10, false));
        let mut st = UiState {
            show_media: true,
            missing: [gone.clone()].into_iter().collect(),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let mut words = String::new();
        for _ in 0..3 {
            words = media_frame_with(&show, &mut st, &ctx, None, &mut probes).0;
        }
        assert!(words.contains("render.mov"), "{words}");
        assert!(words.contains("NotchLC · 12-bit"), "{words}");
        for not in ["PNG", "TIFF", "ProRes"] {
            assert!(!words.contains(not), "{not} in {words}");
        }
    }

    /// A cue's file line says the coding of a film read here, without its
    /// depth when only the primary's account of it is known, and none for a
    /// still or an image sequence.
    #[test]
    fn a_cues_file_line_says_its_films_coding() {
        let film = picture_info("notchlc", 12, false);
        assert_eq!(
            file_info_words(&film, false, true),
            "1920×1080 · 25.00 fps · NotchLC · 12-bit · 0:10.0 · no audio"
        );
        assert!(file_info_words(&film, false, false).contains("· NotchLC · 0:10"));
        assert!(!file_info_words(&film, true, true).contains("NotchLC"));
        let still = picture_info("png", 8, true);
        assert_eq!(file_info_words(&still, false, true), "1920×1080 · no audio");
    }

    /// *Convert to Hap* is offered for a film that isn't Hap, with the
    /// NotchLC note for NotchLC, and not for Hap or a file with no picture.
    #[test]
    fn convert_to_hap_says_notchlc_is_a_playback_codec() {
        assert_eq!(hap_offer(&picture_info("h264", 8, false)), Some(None));
        assert_eq!(hap_offer(&picture_info("hap", 8, false)), None);
        let note = hap_offer(&picture_info("notchlc", 12, false))
            .flatten()
            .expect("a note for NotchLC");
        assert!(note.contains("already made for playback"), "{note}");
        assert!(note.contains(&settings::STATISTICS_ITEM.path()), "{note}");
        let mut sound = picture_info("h264", 8, false);
        sound.video = None;
        sound.has_audio = true;
        assert_eq!(hap_offer(&sound), None);
    }

    fn where_words(
        show: &Show,
        st: &mut UiState,
        ctx: &egui::Context,
        words: &str,
    ) -> Option<Pos2> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0))),
            ..Default::default()
        };
        let mut o = ctx.run_ui(input, |ui| {
            media_window(
                ui.ctx(),
                show,
                &mut crate::media::ProbeCache::default(),
                None,
                st,
                &mut Vec::new(),
            )
        });
        o.textures_delta.clear();
        o.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == words => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
    }

    /// A text template whose font file is gone: the media window says so,
    /// counts it, and a folder search finds it again.
    #[test]
    fn a_templates_missing_font_is_in_the_media_window_and_found_again() {
        let d = std::env::temp_dir().join(format!("newq_tmpl_font_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("new")).unwrap();
        let font = crate::fonts::tests::hack_file(&d.join("new"));
        let gone = d.join("old").join("Hack-Regular.ttf");
        let mut show = Show::default();
        let mut cue = show.make_cue(CueType::Text, None, 0);
        if let CueKind::Text(t) = &mut cue.kind {
            t.media.file = gone.clone();
        }
        show.set_template(&cue);
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        st.check_media(&show);
        assert!(st.show_media, "the window opens");
        let ctx = egui::Context::default();
        st.missing_asked = None;
        refresh_missing(&ctx, &show, &mut st);
        let t0 = std::time::Instant::now();
        while st.missing_check.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the check never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            refresh_missing(&ctx, &show, &mut st);
        }
        assert_eq!(st.missing_count(&show), 1);
        let mut words = String::new();
        for _ in 0..3 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 1 files can't be found."), "{words}");
        assert!(words.contains("A cue template's font file"), "{words}");
        // The folder search can be asked for, and finds it.
        let at = where_words(&show, &mut st, &ctx, "Search a folder for missing files…")
            .expect("the button");
        let (_, actions) = media_frame(&show, &mut st, &ctx, Some(at));
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::AskFile(DialogFor::RelinkFolder))),
            "enabled"
        );
        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_folder_search(&mut show, &mut st);
        assert_eq!(show.templates[0].kind.media().unwrap().file, font);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A show moved without its venue model: the media window opens by
    /// itself, lists the model (and the file beside it it reads), and the
    /// model is found again by a folder search or by hand.
    #[test]
    fn a_missing_venue_model_is_in_the_media_window_and_found_again() {
        let d = media_dir("venue");
        let mut show = Show::default();
        video_cue(&mut show, d.join("new/a.mp4"));
        show.stage3d.venue = Some(crate::stage3d::Venue::new(PathBuf::from(
            "/old/place/venue/room.obj",
        )));
        let room = d.join("new/venue/room.obj");
        std::fs::create_dir_all(room.parent().unwrap()).unwrap();
        std::fs::write(
            &room,
            "mtllib room.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        )
        .unwrap();
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        st.check_media(&show);
        assert!(st.show_media, "only the venue is missing: the window opens");
        let ctx = egui::Context::default();
        let check = |show: &Show, st: &mut UiState| {
            st.missing_asked = None;
            refresh_missing(&ctx, show, st);
            let t0 = std::time::Instant::now();
            while st.missing_check.is_some() {
                assert!(t0.elapsed().as_secs() < 10, "the check never finished");
                std::thread::sleep(std::time::Duration::from_millis(5));
                refresh_missing(&ctx, show, st);
            }
        };
        check(&show, &mut st);
        assert_eq!(st.missing_count(&show), 1);
        let mut words = String::new();
        for _ in 0..3 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 2 files can't be found."), "{words}");
        assert!(words.contains("3D stage: the venue model"), "{words}");
        // By hand: Locate… asks where it is now.
        let at = where_words(&show, &mut st, &ctx, "Locate…").expect("a Locate button");
        let (_, actions) = media_frame(&show, &mut st, &ctx, Some(at));
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::AskFile(DialogFor::LocateVenue))),
            "{}",
            actions.len()
        );
        let answer = DialogFor::LocateVenue.answer(room.clone(), false);
        assert!(matches!(answer, Action::RelinkVenue(p) if p == room));
        // A folder search finds it too.
        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_folder_search(&mut show, &mut st);
        assert_eq!(show.stage3d.venue.as_ref().unwrap().path, room);
        assert!(
            st.media_note.starts_with("Found 1 of 1"),
            "{}",
            st.media_note
        );
        // Here now, it reads a materials file that isn't: listed, with
        // where to put it, and nothing to look for.
        check(&show, &mut st);
        assert_eq!(st.missing_count(&show), 1);
        for _ in 0..2 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 3 files can't be found."), "{words}");
        assert!(
            words.contains("3D stage: a file the venue model uses"),
            "{words}"
        );
        assert!(words.contains("Put it back in"), "{words}");
        assert!(relink::missing_files(&show).is_empty());
        // And by hand, to another copy.
        let other = d.join("new/elsewhere/room.obj");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::copy(&room, &other).unwrap();
        apply(
            Action::RelinkVenue(other.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.stage3d.venue.as_ref().unwrap().path, other);
        assert!(st.media_note.contains("venue model"), "{}", st.media_note);
        // Not in show mode.
        assert!(Action::RelinkVenue(other).edits_the_show());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A display's MPCDI file missing from here is in the media window once
    /// (with the displays using it), found again by hand (*Locate…*) or by a
    /// folder search for every display using it, and copied with the media.
    #[test]
    fn a_missing_mpcdi_file_is_in_the_media_window_found_again_and_collected() {
        let d = media_dir("mpcdi");
        let mut show = Show::default();
        video_cue(&mut show, d.join("new/a.mp4"));
        let old = PathBuf::from("/old/place/cal/wall.mpcdi");
        let second = show.add_display();
        show.outputs[0].name = "Left".into();
        show.outputs[0].mpcdi = Some(crate::show::MpcdiRef::new(old.clone(), "L".into()));
        let o = show.outputs.iter_mut().find(|o| o.id == second).unwrap();
        o.name = "Right".into();
        o.mpcdi = Some(crate::show::MpcdiRef::new(old.clone(), "R".into()));
        let found = d.join("new/cal/wall.mpcdi");
        std::fs::create_dir_all(found.parent().unwrap()).unwrap();
        std::fs::write(&found, b"a line-up").unwrap();
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        st.check_media(&show);
        assert!(
            st.show_media,
            "only the MPCDI file is missing: the window opens"
        );
        let ctx = egui::Context::default();
        st.missing_asked = None;
        refresh_missing(&ctx, &show, &mut st);
        let t0 = std::time::Instant::now();
        while st.missing_check.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the check never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            refresh_missing(&ctx, &show, &mut st);
        }
        assert_eq!(st.missing_count(&show), 1, "once for both displays");
        let mut words = String::new();
        for _ in 0..3 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 2 files can't be found."), "{words}");
        assert!(
            words
                .contains("The MPCDI file of displays \u{201c}Left\u{201d}, \u{201c}Right\u{201d}"),
            "{words}"
        );
        // By hand: Locate… asks where it is now.
        let at = where_words(&show, &mut st, &ctx, "Locate…").expect("a Locate button");
        let (_, actions) = media_frame(&show, &mut st, &ctx, Some(at));
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, Action::AskFile(DialogFor::LocateMpcdi(p)) if *p == old)),
            "{}",
            actions.len()
        );
        let answer = DialogFor::LocateMpcdi(old.clone()).answer(found.clone(), false);
        assert!(matches!(&answer, Action::RelinkMpcdi(o, p) if *o == old && *p == found));
        assert!(answer.edits_the_show(), "not in show mode");
        // A folder search finds it too, for both displays.
        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_folder_search(&mut show, &mut st);
        assert_eq!(show.mpcdi_paths(), vec![found.clone()]);
        assert_eq!(
            show.output(second).unwrap().mpcdi.as_ref().unwrap().region,
            "R"
        );
        // Copied with the media, and both displays follow the copy.
        apply(
            Action::CollectMedia(d.join("together")),
            &mut show,
            &mut e,
            &mut st,
        );
        let t0 = std::time::Instant::now();
        while st.collect_job.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the copy never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            poll_collect(&ctx, &mut show, &mut st);
        }
        assert!(d.join("together/wall.mpcdi").is_file(), "{}", st.media_note);
        assert_eq!(show.mpcdi_paths(), vec![d.join("together/wall.mpcdi")]);
    }

    /// A show moved without the model file two screens are made of: the
    /// media window opens by itself, lists it once (by its screens' names)
    /// with what it reads beside it, and it is found again by a folder
    /// search or by hand; copying the media together takes it along.
    #[test]
    fn a_missing_model_screens_file_is_in_the_media_window_and_found_again() {
        use crate::stage3d::{LengthUnit, SurfaceShape, UpAxis};
        let d = media_dir("screens");
        let mut show = Show::default();
        video_cue(&mut show, d.join("new/a.mp4"));
        for name in ["Left", "Right"] {
            let id = show.add_surface(Some(SurfaceShape::Model {
                path: PathBuf::from("/old/place/set/panel.obj"),
                object: None,
                units: LengthUnit::Metres,
                up: UpAxis::Y,
                bounds: [[0.0; 3], [1.0, 1.0, 0.0]],
                triangles: 1,
            }));
            show.stage3d.surface_mut(id).unwrap().name = name.into();
        }
        let panel = d.join("new/set/panel.obj");
        std::fs::create_dir_all(panel.parent().unwrap()).unwrap();
        std::fs::write(
            &panel,
            "mtllib panel.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        )
        .unwrap();
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        st.check_media(&show);
        assert!(st.show_media, "only the model is missing: the window opens");
        let ctx = egui::Context::default();
        let check = |show: &Show, st: &mut UiState| {
            st.missing_asked = None;
            refresh_missing(&ctx, show, st);
            let t0 = std::time::Instant::now();
            while st.missing_check.is_some() {
                assert!(t0.elapsed().as_secs() < 10, "the check never finished");
                std::thread::sleep(std::time::Duration::from_millis(5));
                refresh_missing(&ctx, show, st);
            }
        };
        check(&show, &mut st);
        assert_eq!(st.missing_count(&show), 1, "once for both screens");
        let mut words = String::new();
        for _ in 0..3 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 2 files can't be found."), "{words}");
        assert!(
            words.contains(
                "3D stage: the model of screens \u{201c}Left\u{201d}, \u{201c}Right\u{201d}"
            ),
            "{words}"
        );
        // By hand: Locate… asks where it is now.
        let at = where_words(&show, &mut st, &ctx, "Locate…").expect("a Locate button");
        let (_, actions) = media_frame(&show, &mut st, &ctx, Some(at));
        let old = PathBuf::from("/old/place/set/panel.obj");
        assert!(
            actions.iter().any(
                |a| matches!(a, Action::AskFile(DialogFor::LocateScreenModel(p)) if *p == old)
            ),
            "{}",
            actions.len()
        );
        let answer = DialogFor::LocateScreenModel(old.clone()).answer(panel.clone(), false);
        assert!(matches!(&answer, Action::RelinkScreenModel(o, p) if *o == old && *p == panel));
        assert!(answer.edits_the_show(), "not in show mode");
        // A folder search finds it too, for both screens.
        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_folder_search(&mut show, &mut st);
        let paths: Vec<PathBuf> = show.stage3d.model_paths_mut().map(|p| p.clone()).collect();
        assert_eq!(paths, vec![panel.clone(), panel.clone()]);
        assert!(
            st.media_note.starts_with("Found 1 of 1"),
            "{}",
            st.media_note
        );
        // Here now, it reads a materials file that isn't: listed, with
        // where to put it, and nothing to look for.
        check(&show, &mut st);
        assert_eq!(st.missing_count(&show), 1);
        for _ in 0..2 {
            words = media_frame(&show, &mut st, &ctx, None).0;
        }
        assert!(words.contains("1 of 3 files can't be found."), "{words}");
        assert!(
            words.contains("3D stage: a file a screen's model uses"),
            "{words}"
        );
        assert!(relink::missing_files(&show).is_empty());
        // And by hand, to another copy: both screens follow.
        let other = d.join("new/elsewhere/panel.obj");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::copy(&panel, &other).unwrap();
        apply(
            Action::RelinkScreenModel(panel.clone(), other.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        let paths: Vec<PathBuf> = show.stage3d.model_paths_mut().map(|p| p.clone()).collect();
        assert_eq!(paths, vec![other.clone(), other.clone()]);
        assert!(
            st.media_note.contains("2 screens' models"),
            "{}",
            st.media_note
        );
        // Copied together: the model goes along and the screens follow.
        std::fs::write(d.join("new/elsewhere/panel.mtl"), "newmtl m\n").unwrap();
        check(&show, &mut st);
        assert_eq!(st.missing_count(&show), 0);
        let dest = d.join("together");
        apply(
            Action::CollectMedia(dest.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        let t0 = std::time::Instant::now();
        while st.collect_job.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the copy never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            poll_collect(&ctx, &mut show, &mut st);
        }
        let paths: Vec<PathBuf> = show.stage3d.model_paths_mut().map(|p| p.clone()).collect();
        assert_eq!(paths, vec![dest.join("panel.obj"), dest.join("panel.obj")]);
        assert!(dest.join("panel.mtl").is_file(), "with what it reads");
        assert!(
            st.media_note
                .contains("1 cue and 2 screens' models now use"),
            "{}",
            st.media_note
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_media_opens_the_window_and_a_folder_search_relinks_it() {
        let d = media_dir("search");
        let mut show = Show::default();
        let a = video_cue(&mut show, PathBuf::from("/old/place/a.mp4"));
        let b = video_cue(&mut show, PathBuf::from("/old/place/b.mp4"));
        let lost = video_cue(&mut show, PathBuf::from("/old/place/lost.mp4"));
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        st.check_media(&show);
        assert!(st.show_media, "files are missing, so the window opens");
        frame_end(&show, &mut st, 0.0, false);

        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_folder_search(&mut show, &mut st);
        assert_eq!(file_of(&show, a), d.join("new/a.mp4"));
        assert_eq!(file_of(&show, b), d.join("new/b.mp4"));
        assert_eq!(file_of(&show, lost), PathBuf::from("/old/place/lost.mp4"));
        assert!(
            st.media_note.starts_with("Found 2 of 3"),
            "{}",
            st.media_note
        );
        assert_eq!(relink::missing(&show).len(), 1);
        // It is one step in the undo history.
        frame_end(&show, &mut st, 1.0, true);
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(relink::missing(&show).len(), 3);

        // Nothing missing: opening a show doesn't pop the window.
        let mut ok = Show::default();
        video_cue(&mut ok, d.join("new/a.mp4"));
        let mut st2 = UiState::default();
        st2.check_media(&ok);
        assert!(!st2.show_media);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn locating_one_file_relinks_every_cue_that_shared_it() {
        let d = media_dir("locate");
        let mut show = Show::default();
        let old = PathBuf::from("/old/shared.mp4");
        let one = video_cue(&mut show, old.clone());
        let two = video_cue(&mut show, old);
        let other = video_cue(&mut show, PathBuf::from("/old/other.mp4"));
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        apply(
            Action::RelinkCue(one, d.join("new/a.mp4")),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(file_of(&show, one), d.join("new/a.mp4"));
        assert_eq!(file_of(&show, two), d.join("new/a.mp4"));
        assert_eq!(file_of(&show, other), PathBuf::from("/old/other.mp4"));
        assert!(
            st.media_note.starts_with("Linked 2 cues"),
            "{}",
            st.media_note
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn searching_a_folder_runs_in_the_background_and_then_relinks_the_cues() {
        let d = media_dir("folder_search");
        let mut show = Show::default();
        let a = video_cue(&mut show, d.join("old/act1/a.mp4"));
        let gone = video_cue(&mut show, d.join("old/gone.mp4"));
        let b = video_cue(&mut show, d.join("old/b.mp4"));
        std::fs::create_dir_all(d.join("new/act1")).unwrap();
        std::fs::write(d.join("new/act1/a.mp4"), "a").unwrap();
        std::fs::write(d.join("new/b.mp4"), "b").unwrap();
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        frame_end(&show, &mut st, 0.0, false);
        apply(
            Action::RelinkFolder(d.join("new")),
            &mut show,
            &mut e,
            &mut st,
        );
        // The request returns at once, with the search still to do.
        assert!(st.folder_search.is_some());
        assert_eq!(file_of(&show, a), d.join("old/act1/a.mp4"), "not yet");
        // A second request while one runs is ignored.
        apply(
            Action::RelinkFolder(d.join("other")),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(st.folder_search.as_ref().unwrap().root, d.join("new"));
        wait_for_folder_search(&mut show, &mut st);
        assert_eq!(file_of(&show, a), d.join("new/act1/a.mp4"));
        assert_eq!(file_of(&show, b), d.join("new/b.mp4"));
        assert_eq!(
            file_of(&show, gone),
            d.join("old/gone.mp4"),
            "not found stays"
        );
        assert!(
            st.media_note.starts_with("Found 2 of 3 missing files"),
            "{}",
            st.media_note
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn collecting_media_copies_in_the_background_and_then_updates_the_cues() {
        let d = media_dir("collect");
        let mut show = Show::default();
        let a = video_cue(&mut show, d.join("new/a.mp4"));
        let b = video_cue(&mut show, d.join("new/b.mp4"));
        let gone = video_cue(&mut show, d.join("new/gone.mp4"));
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        frame_end(&show, &mut st, 0.0, false);
        let dest = d.join("show/media");
        apply(
            Action::CollectMedia(dest.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.collect_job.is_some());
        // A second request while one runs is ignored.
        apply(
            Action::CollectMedia(d.join("other")),
            &mut show,
            &mut e,
            &mut st,
        );
        let ctx = egui::Context::default();
        let t0 = std::time::Instant::now();
        while st.collect_job.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the copy never finished");
            std::thread::sleep(std::time::Duration::from_millis(10));
            poll_collect(&ctx, &mut show, &mut st);
        }
        assert_eq!(file_of(&show, a), dest.join("a.mp4"));
        assert_eq!(file_of(&show, b), dest.join("b.mp4"));
        assert_eq!(
            file_of(&show, gone),
            d.join("new/gone.mp4"),
            "a missing file stays as it was"
        );
        assert_eq!(std::fs::read_to_string(dest.join("b.mp4")).unwrap(), "b");
        assert!(
            st.media_note.starts_with("Copied 2 files"),
            "{}",
            st.media_note
        );
        assert!(
            st.media_note.contains("1 could not be copied"),
            "{}",
            st.media_note
        );
        assert!(!d.join("other").exists(), "the second request was ignored");
        // The change can be undone (the copies stay on disk).
        assert!(st.history.can_undo());
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(file_of(&show, a), d.join("new/a.mp4"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn finding_on_the_computer_suggests_files_and_they_can_all_be_taken() {
        let d = media_dir("find");
        // The show is in d/shows; its media turned up in d/shows/media. (The
        // helper's own copies elsewhere would be fair suggestions too.)
        std::fs::remove_dir_all(d.join("new")).unwrap();
        std::fs::create_dir_all(d.join("shows/media")).unwrap();
        std::fs::write(d.join("shows/media/a.mp4"), "a").unwrap();
        std::fs::write(d.join("shows/media/b.mp4"), "b").unwrap();
        let mut show = Show::default();
        let a = video_cue(&mut show, PathBuf::from("/old/a.mp4"));
        let b = video_cue(&mut show, PathBuf::from("/old/b.mp4"));
        let lost = video_cue(&mut show, PathBuf::from("/old/lost.mp4"));
        let mut e = Engine::for_tests();
        let mut st = UiState {
            show_path: Some(d.join("shows/hamlet.newq")),
            ..UiState::default()
        };
        frame_end(&show, &mut st, 0.0, false);
        apply(Action::FindOnComputer, &mut show, &mut e, &mut st);
        let search = st.search.as_ref().expect("a search started");
        // Suggestions arrive while it is still looking; wait for these two.
        let wanted = relink::missing(&show)
            .into_iter()
            .map(|m| m.1)
            .collect::<Vec<_>>();
        let t0 = std::time::Instant::now();
        let suggested = loop {
            let s = relink::suggestions(&search.state().hits, &wanted);
            if s.len() == 2 {
                break s;
            }
            assert!(t0.elapsed().as_secs() < 20, "no suggestions: {s:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(
            suggested[&PathBuf::from("/old/a.mp4")][0],
            d.join("shows/media/a.mp4")
        );
        // Take them all, as the button does.
        let pairs: Vec<(PathBuf, PathBuf)> = suggested
            .iter()
            .filter_map(|(old, c)| Some((old.clone(), c.first()?.clone())))
            .collect();
        apply(Action::RelinkMany(pairs), &mut show, &mut e, &mut st);
        assert_eq!(file_of(&show, a), d.join("shows/media/a.mp4"));
        assert_eq!(file_of(&show, b), d.join("shows/media/b.mp4"));
        assert_eq!(file_of(&show, lost), PathBuf::from("/old/lost.mp4"));
        assert!(
            st.media_note.starts_with("Linked 2 cues"),
            "{}",
            st.media_note
        );
        // One step to undo.
        frame_end(&show, &mut st, 1.0, true);
        apply(Action::Undo, &mut show, &mut e, &mut st);
        assert_eq!(relink::missing(&show).len(), 3);
        // Nothing missing means nothing to search for.
        let mut fine = Show::default();
        video_cue(&mut fine, d.join("shows/media/a.mp4"));
        st.search = None;
        apply(Action::FindOnComputer, &mut fine, &mut e, &mut st);
        assert!(st.search.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    // ----- Trimming on the waveform ---------------------------------------------------

    #[test]
    fn a_drag_picks_the_nearer_end_and_moves_only_that() {
        // A 10 s file played from 2 s to 6 s.
        assert_eq!(nearest_handle(1.0, 2.0, Some(6.0), 10.0), TrimHandle::In);
        assert_eq!(nearest_handle(3.9, 2.0, Some(6.0), 10.0), TrimHandle::In);
        assert_eq!(nearest_handle(4.1, 2.0, Some(6.0), 10.0), TrimHandle::Out);
        assert_eq!(nearest_handle(9.0, 2.0, Some(6.0), 10.0), TrimHandle::Out);
        // With no out point the out end is the end of the file.
        assert_eq!(nearest_handle(9.5, 2.0, None, 10.0), TrimHandle::Out);
        assert_eq!(nearest_handle(5.0, 2.0, None, 10.0), TrimHandle::In);

        let m = |h, t, s, e| move_handle(h, t, s, e, 10.0);
        assert_eq!(m(TrimHandle::In, 3.0, 2.0, Some(6.0)), (3.0, Some(6.0)));
        assert_eq!(m(TrimHandle::Out, 8.0, 2.0, Some(6.0)), (2.0, Some(8.0)));
        assert_eq!(m(TrimHandle::Out, 8.0, 2.0, None), (2.0, Some(8.0)));
    }

    #[test]
    fn the_ends_stay_in_order_and_inside_the_file() {
        let m = |h, t, s, e| move_handle(h, t, s, e, 10.0);
        // The in point can't pass the out point, or go before the start.
        let (s, e) = m(TrimHandle::In, 9.0, 2.0, Some(6.0));
        assert!((s - (6.0 - MIN_TRIM)).abs() < 1e-9 && e == Some(6.0));
        assert_eq!(m(TrimHandle::In, -3.0, 2.0, Some(6.0)), (0.0, Some(6.0)));
        // Nor can the out point come back past the in point, or run off the end.
        let (s, e) = m(TrimHandle::Out, 0.5, 2.0, Some(6.0));
        assert_eq!(s, 2.0);
        assert!((e.unwrap() - (2.0 + MIN_TRIM)).abs() < 1e-9);
        // Dragged to the end of the file it is no out point at all.
        assert_eq!(m(TrimHandle::Out, 10.0, 2.0, Some(6.0)), (2.0, None));
        assert_eq!(m(TrimHandle::Out, 99.0, 2.0, Some(6.0)), (2.0, None));
        assert_eq!(m(TrimHandle::Out, 9.99, 2.0, Some(6.0)), (2.0, None));
        // With no out point, the in point is limited by the end of the file.
        let (s, e) = m(TrimHandle::In, 12.0, 2.0, None);
        assert!((s - (10.0 - MIN_TRIM)).abs() < 1e-9 && e.is_none());
        // A very short file doesn't break the limits.
        let (s, e) = move_handle(TrimHandle::Out, 0.0, 0.0, None, 0.03);
        assert_eq!(s, 0.0);
        assert!(e.is_none());
    }

    #[test]
    fn exporting_the_cue_sheet_writes_the_file_and_says_so() {
        let dir = std::env::temp_dir().join("newq_ui_export");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut show, mut e, mut st) = running();
        let page = dir.join("sheet.html");
        apply(
            Action::ExportCueSheet(page.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        let text = std::fs::read_to_string(&page).unwrap();
        assert!(text.contains("<table>") && text.contains(&show.cues[0].name));
        let (_, msg) = e.messages.back().unwrap();
        assert!(
            msg.starts_with(&format!("Exported {} cues", show.cues.len())),
            "{msg}"
        );
        let csv = dir.join("sheet.csv");
        apply(
            Action::ExportCueSheet(csv.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(
            std::fs::read_to_string(&csv)
                .unwrap()
                .contains("Number,Name,Type")
        );
        // A place that can't be written to is reported, and nothing else happens.
        apply(
            Action::ExportCueSheet(dir.join("nope/x.csv")),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(e.messages.back().unwrap().1.starts_with("Could not export"));
        assert!(!st.dirty, "exporting isn't an edit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clock_cue_shows_its_time_in_the_list_and_waits_are_readable() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Wait, None, 0);
        c.clock = TimeOfDay::new(18, 30, 0);
        c.hotkey = Some("Q".into());
        assert!(
            name_with_key(&c).ends_with("[Q]   at 18:30:00"),
            "{}",
            name_with_key(&c)
        );
        assert_eq!(fmt_wait(42), "42 s");
        assert_eq!(fmt_wait(754), "12 min 34 s");
        assert_eq!(fmt_wait(3 * 3600 + 5 * 60 + 9), "3 h 05 min");
        assert_eq!(fmt_wait(86_400), "24 h 00 min");
    }

    fn preview(n: u64) -> PreviewOutput {
        PreviewOutput {
            id: OutputId(n),
            name: format!("Output {n}"),
            layers: Vec::new(),
            warp: crate::gpu::IDENTITY,
            mesh: None,
            slice: Geometry::WHOLE,
            canvas: (1920, 1080),
            picture: (1920, 1080),
        }
    }

    /// The mode 0.24's Multiview button meant.
    fn mode_of(multiview: bool) -> crate::dock::PreviewMode {
        if multiview {
            crate::dock::PreviewMode::Multiview
        } else {
            crate::dock::PreviewMode::Single
        }
    }

    #[test]
    fn the_preview_follows_the_menu_but_not_while_editing_corners() {
        let previews = [preview(1), preview(2), preview(3)];
        let pick = |chosen: Option<u64>, editing: Option<u64>| {
            preview_index(&previews, chosen.map(OutputId), editing.map(OutputId))
        };
        assert_eq!(pick(None, None), Some(0), "the first by default");
        assert_eq!(pick(Some(3), None), Some(2));
        assert_eq!(pick(Some(9), None), Some(0), "an output that is gone");
        assert_eq!(pick(Some(3), Some(2)), Some(1), "editing wins");
        assert_eq!(
            pick(Some(2), Some(9)),
            Some(1),
            "editing something not shown"
        );
        assert_eq!(preview_index(&[], None, None), None);
    }

    /// Draw the Preview pane in `pane` (in a scroll area, as docked) of a
    /// window `screen_px` pixels big at `ppp` pixels a point; where the picture went.
    fn drawn_preview(st: &mut UiState, screen_px: Vec2, ppp: f32, pane: Rect, fill: bool) -> Rect {
        let ctx = egui::Context::default();
        ctx.set_zoom_factor(ppp);
        let mut show = Show::default();
        for n in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen_px / ppp)),
                time: Some(1.0 + n as f64 * 0.01),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                let mut pane_ui = ui.new_child(egui::UiBuilder::new().max_rect(pane));
                pane_ui.set_clip_rect(pane);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut pane_ui, |ui| {
                        output_previews(ui, &mut show, st, fill, 0)
                    });
            });
            o.textures_delta.clear();
        }
        ctx.data(|d| d.get_temp::<Rect>(test_key("preview_picture", 0)))
            .expect("the picture is drawn")
    }

    #[test]
    fn the_preview_keeps_the_displays_shape_at_any_pane_size() {
        // A 1920x1080 HDMI display (and a square one), previewed in panes of
        // the main window at its right edge, on a Retina screen and a plain one.
        for canvas in [(1920, 1080), (1080, 1080)] {
            let mut st = UiState::default();
            let mut p = preview(1);
            p.canvas = canvas;
            p.picture = canvas;
            st.previews.push(p);
            let want = canvas.0 as f32 / canvas.1 as f32;
            for ppp in [1.0, 2.0] {
                let screen_px = vec2(1280.0, 760.0) * ppp;
                let right = 1280.0;
                // Narrow and tall, very narrow, wide and short, short at the bottom.
                for pane in [
                    Rect::from_min_max(pos2(right - 220.0, 120.0), pos2(right, 600.0)),
                    Rect::from_min_max(pos2(right - 120.0, 120.0), pos2(right, 700.0)),
                    Rect::from_min_max(pos2(380.0, 120.0), pos2(right, 330.0)),
                    Rect::from_min_max(pos2(846.0, 600.0), pos2(right, 760.0)),
                ] {
                    let what = format!("{canvas:?} at {ppp}x in {pane:?}");
                    let r = drawn_preview(&mut st, screen_px, ppp, pane, true);
                    assert!(
                        (r.width() / r.height() - want).abs() < 0.01 * want,
                        "{what}: drawn {r:?}"
                    );
                    assert!(
                        pane.expand(0.5).contains_rect(r),
                        "{what}: {r:?} runs out of the pane"
                    );
                    // What egui gives the GPU as the viewport (clamped to the
                    // window) keeps the shape too.
                    let px = egui::PaintCallbackInfo {
                        viewport: r,
                        clip_rect: pane,
                        pixels_per_point: ppp,
                        screen_size_px: [screen_px.x as u32, screen_px.y as u32],
                    }
                    .viewport_in_pixels();
                    let got = px.width_px as f32 / px.height_px.max(1) as f32;
                    assert!(
                        (got - want).abs() < 2.0 / px.height_px.max(1) as f32 * want + 0.01,
                        "{what}: the viewport is {}x{}",
                        px.width_px,
                        px.height_px
                    );
                }
            }
        }
        // In the Operator view's column (more below it): the picture's own
        // height across the column, whatever is in sight, scrolled if need be.
        let mut st = UiState::default();
        st.previews.push(preview(1));
        let column = Rect::from_min_max(pos2(900.0, 600.0), pos2(1280.0, 760.0));
        let r = drawn_preview(&mut st, vec2(1280.0, 760.0), 1.0, column, false);
        assert!(r.width() > 350.0 && r.height() > 190.0, "{r:?}");
        assert!((r.width() / r.height() - 16.0 / 9.0).abs() < 0.01, "{r:?}");
    }

    /// Draw the Preview pane (in a scroll area, as docked) in `pane` of a window
    /// `screen_px` pixels big at `ppp` pixels a point, with `st`'s outputs; how many pictures
    /// it painted and the multiview's tiles (picture, cell), if it drew them.
    fn preview_frames(
        st: &mut UiState,
        screen_px: Vec2,
        ppp: f32,
        pane: Rect,
    ) -> (usize, Vec<(Rect, Rect)>) {
        fn count(s: &egui::epaint::Shape) -> usize {
            match s {
                egui::epaint::Shape::Callback(_) => 1,
                egui::epaint::Shape::Vec(v) => v.iter().map(count).sum(),
                _ => 0,
            }
        }
        let ctx = egui::Context::default();
        ctx.set_zoom_factor(ppp);
        let mut show = Show::default();
        let mut painted = 0;
        for n in 0..3 {
            ctx.data_mut(|d| d.remove_temp::<Vec<(Rect, Rect)>>(test_key("multiview_tiles", 0)));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen_px / ppp)),
                time: Some(1.0 + n as f64 * 0.01),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                let mut pane_ui = ui.new_child(egui::UiBuilder::new().max_rect(pane));
                pane_ui.set_clip_rect(pane);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut pane_ui, |ui| {
                        output_previews(ui, &mut show, st, true, 0)
                    });
            });
            o.textures_delta.clear();
            painted = o.shapes.iter().map(|c| count(&c.shape)).sum();
        }
        let tiles = ctx
            .data(|d| d.get_temp::<Vec<(Rect, Rect)>>(test_key("multiview_tiles", 0)))
            .unwrap_or_default();
        (painted, tiles)
    }

    /// How many outputs the Preview pane paints with the given settings.
    fn painted_previews(outputs: u64, multiview: bool, editing: Option<u64>, width: f32) -> usize {
        let mut st = UiState {
            previews: (1..=outputs).map(preview).collect(),
            geometry_edit: editing.map(OutputId),
            ..UiState::default()
        };
        st.layout.preview_mut(0).mode = mode_of(multiview);
        let pane = Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.0));
        preview_frames(&mut st, vec2(width, 1400.0), 1.0, pane).0
    }

    #[test]
    fn the_multiview_shows_every_output_and_the_toggle_goes_back_to_one() {
        // One output has nothing to toggle.
        assert_eq!(painted_previews(1, true, None, 900.0), 1);
        for width in [260.0, 600.0, 1400.0] {
            assert_eq!(
                painted_previews(3, true, None, width),
                3,
                "multiview at {width}"
            );
            assert_eq!(painted_previews(3, false, None, width), 1, "one at {width}");
            // Sixteen displays, each with its own slot.
            assert_eq!(
                painted_previews(16, true, None, width),
                16,
                "sixteen at {width}"
            );
            // More than there are slots: no two tiles share one.
            assert_eq!(
                painted_previews(20, true, None, width),
                crate::gpu::MULTI_SLOTS,
                "twenty at {width}"
            );
            // Corners being edited: only that output, as before.
            assert_eq!(
                painted_previews(3, true, Some(2), width),
                1,
                "editing at {width}"
            );
        }
    }

    #[test]
    fn the_multiview_keeps_each_displays_shape_at_the_windows_edge() {
        // A display, a tall sub display, a 16:10 one and a part of a wide picture,
        // in panes at the main window's right edge, on a Retina screen and a plain one.
        let canvases = [(1920, 1080), (1080, 1920), (1280, 800), (960, 1080)];
        let mut st = UiState::default();
        for (n, c) in canvases.iter().enumerate() {
            let mut p = preview(n as u64 + 1);
            p.canvas = *c;
            p.picture = if n == 3 { (3840, 1080) } else { *c };
            st.previews.push(p);
        }
        st.layout.preview_mut(0).mode = mode_of(true);
        for ppp in [1.0, 2.0] {
            let screen_px = vec2(1280.0, 760.0) * ppp;
            let right = 1280.0;
            for pane in [
                Rect::from_min_max(pos2(right - 220.0, 120.0), pos2(right, 760.0)),
                Rect::from_min_max(pos2(right - 500.0, 120.0), pos2(right, 760.0)),
                Rect::from_min_max(pos2(380.0, 500.0), pos2(right, 760.0)),
            ] {
                let what = format!("at {ppp}x in {pane:?}");
                let (painted, tiles) = preview_frames(&mut st, screen_px, ppp, pane);
                assert_eq!(painted, 4, "{what}");
                assert_eq!(tiles.len(), 4, "{what}");
                for ((picture, cell), c) in tiles.iter().zip(canvases) {
                    let want = c.0 as f32 / c.1 as f32;
                    assert!(
                        (picture.width() / picture.height() - want).abs() < 0.01 * want,
                        "{what}: {c:?} drawn {picture:?}"
                    );
                    assert!(cell.expand(0.5).contains_rect(*picture), "{what}");
                    // Never past the pane's sides, so the window's edge doesn't
                    // cut the viewport.
                    assert!(
                        cell.left() >= pane.left() - 0.5 && cell.right() <= pane.right() + 0.5,
                        "{what}: {c:?} in {cell:?} runs out of the pane"
                    );
                }
                // A narrow pane: one column; a wide one: two.
                let lefts: HashSet<i32> = tiles.iter().map(|(_, c)| c.left() as i32).collect();
                let want_cols = if pane.width() < 2.0 * MULTIVIEW_MIN_TILE + 2.0 * MULTIVIEW_GAP {
                    1
                } else {
                    2
                };
                assert_eq!(lefts.len(), want_cols, "{what}");
            }
        }
    }

    #[test]
    fn the_multiview_says_which_displays_it_shows_past_its_tiles() {
        assert_eq!(multiview_count(3), "3 displays");
        assert_eq!(multiview_count(16), "16 displays");
        assert_eq!(multiview_count(20), "the first 16 of 20 displays");
    }

    #[test]
    fn the_number_tick_is_offered_only_for_patterns_that_draw_a_number() {
        // Each pattern that claims a number really draws one, and the others don't.
        for k in PatternKind::ALL {
            let with = crate::pattern::render(k, 192, 108, 1);
            let without = crate::pattern::render(k, 192, 108, 0);
            assert_eq!(with != without, k.draws_number(), "{k:?}");
        }
    }

    #[test]
    fn the_multiview_lays_its_tiles_out_by_the_width_of_the_pane() {
        assert_eq!(multiview_columns(2, 1000.0, 8.0), 2);
        assert_eq!(multiview_columns(4, 1000.0, 8.0), 2);
        assert_eq!(multiview_columns(5, 1000.0, 8.0), 3);
        assert_eq!(multiview_columns(16, 1000.0, 8.0), 4);
        // Narrow: tiles are not made smaller than the minimum.
        assert_eq!(multiview_columns(4, 300.0, 8.0), 1);
        assert_eq!(multiview_columns(9, 420.0, 8.0), 2);
        assert_eq!(multiview_columns(3, 0.0, 8.0), 1);
        assert_eq!(multiview_columns(3, -50.0, 8.0), 1);
    }

    #[test]
    fn every_tile_of_the_multiview_has_a_slot_of_its_own() {
        use crate::gpu::MULTI_SLOTS;
        let mut seen = HashSet::new();
        for n in 0..MULTI_SLOTS as u8 {
            assert!(
                seen.insert(Slot::Multi(n).index()),
                "tile {n} shares a slot"
            );
        }
        for other in [
            Slot::Preview,
            Slot::Screen,
            Slot::Window(0),
            Slot::Window(7),
            Slot::Capture(0),
            Slot::Capture(1),
        ] {
            assert!(
                !seen.contains(&other.index()),
                "{other:?} is in the multiview's slots"
            );
        }
        // Every preview host (several panes, the Operator view, the
        // workspace's monitor, the Editor view, the Audition window) has a single slot and tiles of its own, none
        // shared with another's or with a window's or a stream's.
        use crate::dock::{
            AUDITION_PREVIEW, EDITOR_PREVIEW, OPERATOR_PREVIEW, PANE_INSTANCES, WORKSPACE_PREVIEW,
        };
        let mut all: HashSet<usize> = (0..8)
            .map(|n| Slot::Window(n).index())
            .chain([0, 1].map(|n| Slot::Capture(n).index()))
            .chain([Slot::Screen.index()])
            .collect();
        for host in [
            0,
            1,
            2,
            3,
            PANE_INSTANCES - 1,
            WORKSPACE_PREVIEW,
            OPERATOR_PREVIEW,
            EDITOR_PREVIEW,
            AUDITION_PREVIEW,
        ] {
            let places = std::iter::once(Slot::single(host))
                .chain((0..MULTI_SLOTS as u8).map(|n| Slot::tile(host, n)));
            for s in places {
                assert!(all.insert(s.index()), "{s:?} of host {host} is shared");
            }
        }
        // The first pane's are the slots there have always been.
        assert_eq!(Slot::single(0), Slot::Preview);
        assert_eq!(Slot::tile(0, 3), Slot::Multi(3));
    }

    /// What the Preview pane drew in each of `frames` (each a list of input
    /// events) in a 1280x900 window, with `show`'s layout: how many pictures were
    /// painted in the last, the tiles (picture, cell) and (slot, output) of each tile.
    #[allow(clippy::type_complexity)]
    fn layout_frames(
        st: &mut UiState,
        show: &mut Show,
        pane: Rect,
        frames: Vec<Vec<egui::Event>>,
    ) -> (usize, Vec<(Rect, Rect)>, Vec<(u8, Option<OutputId>)>) {
        fn count(s: &egui::epaint::Shape) -> usize {
            match s {
                egui::epaint::Shape::Callback(_) => 1,
                egui::epaint::Shape::Vec(v) => v.iter().map(count).sum(),
                _ => 0,
            }
        }
        let ctx = egui::Context::default();
        let mut painted = 0;
        for (n, events) in frames.into_iter().enumerate() {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 900.0))),
                time: Some(1.0 + n as f64 * 0.05),
                events,
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                let mut pane_ui = ui.new_child(egui::UiBuilder::new().max_rect(pane));
                pane_ui.set_clip_rect(pane);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut pane_ui, |ui| output_previews(ui, show, st, true, 0));
            });
            o.textures_delta.clear();
            painted = o.shapes.iter().map(|c| count(&c.shape)).sum();
        }
        let tiles = ctx
            .data(|d| d.get_temp::<Vec<(Rect, Rect)>>(test_key("multiview_tiles", 0)))
            .unwrap_or_default();
        let slots = ctx
            .data(|d| d.get_temp::<Vec<(u8, Option<OutputId>)>>(test_key("multiview_slots", 0)))
            .unwrap_or_default();
        (painted, tiles, slots)
    }

    fn still(n: usize) -> Vec<Vec<egui::Event>> {
        vec![Vec::new(); n]
    }

    #[test]
    fn a_three_by_three_layout_draws_nine_tiles_in_order_each_in_its_slot() {
        use crate::multiview::{Layout, Shape};
        // Four outputs, one of them a tall sub display; output 2 is in two tiles,
        // tile 5 is empty and tile 7 names an output that has gone.
        let mut st = UiState::default();
        for n in 1..=4 {
            let mut p = preview(n);
            if n == 3 {
                p.canvas = (1080, 1920);
                p.picture = (1080, 1920);
            }
            st.previews.push(p);
        }
        st.layout.preview_mut(0).mode = mode_of(true);
        let o = |n| Some(OutputId(n));
        let mut show = Show {
            multiview: Some(Layout {
                shape: Shape::Grid { cols: 3, rows: 3 },
                tiles: vec![o(1), o(2), o(3), o(4), o(2), None, o(1), o(99), o(4)],
            }),
            ..Show::default()
        };
        let pane = Rect::from_min_max(pos2(200.0, 50.0), pos2(1100.0, 900.0));
        let (painted, tiles, slots) = layout_frames(&mut st, &mut show, pane, still(3));
        assert_eq!(tiles.len(), 9);
        assert_eq!(painted, 7, "nine tiles less the empty and the gone");
        assert_eq!(
            slots,
            vec![
                (0, o(1)),
                (1, o(2)),
                (2, o(3)),
                (3, o(4)),
                (4, o(2)),
                (5, None),
                (6, o(1)),
                (7, None),
                (8, o(4)),
            ],
            "in order, a slot per place"
        );
        // Row by row, three across, inside the pane; each picture its display's shape.
        for (i, (picture, cell)) in tiles.iter().enumerate() {
            assert!(
                cell.left() >= pane.left() - 0.5 && cell.right() <= pane.right() + 0.5,
                "{i}: {cell:?}"
            );
            if let Some(id) = slots[i].1 {
                let c = st.previews.iter().find(|p| p.id == id).unwrap().canvas;
                let want = c.0 as f32 / c.1 as f32;
                assert!(
                    (picture.width() / picture.height() - want).abs() < 0.01 * want,
                    "{i}: {picture:?}"
                );
                assert!(cell.expand(0.5).contains_rect(*picture));
            }
        }
        let tops: Vec<i32> = tiles.iter().map(|(_, c)| c.top() as i32).collect();
        assert!(tops[0] == tops[1] && tops[1] == tops[2] && tops[2] < tops[3]);
        assert!(tops[3] == tops[5] && tops[5] < tops[6]);
        let lefts: Vec<i32> = tiles.iter().map(|(_, c)| c.left() as i32).collect();
        assert!(lefts[0] < lefts[1] && lefts[1] < lefts[2] && lefts[0] == lefts[3]);
        // The header names the arrangement.
        assert_eq!(show.multiview.as_ref().unwrap().shape.label(), "3 × 3");
    }

    #[test]
    fn one_large_tile_goes_over_the_small_ones() {
        use crate::multiview::{Layout, Shape};
        let mut st = UiState {
            previews: (1..=4).map(preview).collect(),
            ..UiState::default()
        };
        st.layout.preview_mut(0).mode = mode_of(true);
        let ids: Vec<OutputId> = (1..=4).map(OutputId).collect();
        let mut show = Show {
            multiview: Some(Layout::new(Shape::Big { small: 3 }, &ids)),
            ..Show::default()
        };
        let pane = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 900.0));
        let (painted, tiles, slots) = layout_frames(&mut st, &mut show, pane, still(3));
        assert_eq!(painted, 4);
        assert_eq!(
            slots.iter().map(|s| s.1).collect::<Vec<_>>(),
            [1, 2, 3, 4].map(|n| Some(OutputId(n)))
        );
        let big = tiles[0].0;
        for (small, _) in &tiles[1..] {
            assert!(small.top() > big.bottom(), "{small:?} under {big:?}");
            assert!(small.width() * 2.5 < big.width());
        }
        assert!((big.width() / big.height() - 16.0 / 9.0).abs() < 0.02);
    }

    /// Mouse events that drag from `from` to `to`, a frame each step.
    fn drag_events(from: Pos2, to: Pos2) -> Vec<Vec<egui::Event>> {
        let press = |p, pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut frames = vec![
            vec![egui::Event::PointerMoved(from)],
            vec![press(from, true)],
        ];
        for k in 1..=8 {
            let p = from + (to - from) * (k as f32 / 8.0);
            frames.push(vec![egui::Event::PointerMoved(p)]);
        }
        frames.push(vec![press(to, false)]);
        frames.push(Vec::new());
        frames.push(Vec::new());
        frames
    }

    #[test]
    fn dragging_a_tile_onto_another_swaps_them() {
        use crate::multiview::{Layout, Shape};
        let mut st = UiState {
            previews: (1..=4).map(preview).collect(),
            ..UiState::default()
        };
        st.layout.preview_mut(0).mode = mode_of(true);
        let ids: Vec<OutputId> = (1..=4).map(OutputId).collect();
        let mut show = Show {
            multiview: Some(Layout::new(Shape::Grid { cols: 2, rows: 2 }, &ids)),
            ..Show::default()
        };
        let pane = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 900.0));
        let (_, tiles, _) = layout_frames(&mut st, &mut show, pane, still(2));
        let (from, to) = (tiles[0].1.center(), tiles[3].1.center());
        let mut frames = still(1);
        frames.extend(drag_events(from, to));
        let (_, _, slots) = layout_frames(&mut st, &mut show, pane, frames);
        let o = |n| Some(OutputId(n));
        assert_eq!(
            show.multiview.as_ref().unwrap().tiles,
            vec![o(4), o(2), o(3), o(1)]
        );
        assert_eq!(slots[0], (0, o(4)), "drawn as it is now");

        // On the automatic grid, a drag makes a layout of it first.
        let mut show = Show::default();
        let (_, tiles, _) = layout_frames(&mut st, &mut show, pane, still(2));
        assert_eq!(tiles.len(), 4);
        let mut frames = still(1);
        frames.extend(drag_events(tiles[1].1.center(), tiles[2].1.center()));
        layout_frames(&mut st, &mut show, pane, frames);
        let l = show.multiview.expect("a layout was made");
        assert_eq!(l.shape, Shape::Grid { cols: 2, rows: 2 });
        assert_eq!(l.tiles, vec![o(1), o(3), o(2), o(4)]);
    }

    #[test]
    fn every_preview_asks_the_governor_and_says_when_it_gives_way() {
        use crate::preview_pace::{Cap, Level, PreviewId};
        // The pane drawn with `level`, `cap` and the multiview on or off: what
        // its header said, which previews asked, and the single preview's pace.
        let draw = |level: Level, cap: Cap, multiview: bool| {
            let mut st = UiState {
                previews: (1..=3).map(preview).collect(),
                ..UiState::default()
            };
            st.preview_governor.force(level);
            st.layout.preview_mut(0).mode = mode_of(multiview);
            st.prefs.preview_cap = cap;
            let ctx = egui::Context::default();
            let mut show = Show::default();
            let pane = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 900.0));
            for _ in 0..2 {
                let input = RawInput {
                    screen_rect: Some(pane),
                    ..Default::default()
                };
                let mut o =
                    ctx.run_ui(input, |ui| output_previews(ui, &mut show, &mut st, true, 0));
                o.textures_delta.clear();
            }
            let said = ctx
                .data(|d| d.get_temp::<Option<String>>(test_key("preview_notice", 0)))
                .expect("the pane was drawn");
            let asked: HashSet<PreviewId> =
                st.preview_governor.asked.borrow().iter().copied().collect();
            (said, asked, preview_pace(&st, PreviewId::Single(0), 1))
        };
        // The single preview and every multiview tile ask, at every level.
        for level in Level::ALL {
            let (_, asked, _) = draw(level, Cap::Automatic, false);
            assert_eq!(asked, HashSet::from([PreviewId::Single(0)]), "{level:?}");
            let (_, asked, _) = draw(level, Cap::Automatic, true);
            let tiles: HashSet<PreviewId> = (0..3).map(|n| PreviewId::Tile(0, n)).collect();
            assert_eq!(asked, tiles, "{level:?}");
        }
        for multiview in [false, true] {
            let (said, _, pace) = draw(Level::Full, Cap::Automatic, multiview);
            assert_eq!(said, None, "nothing said at full rate");
            assert_eq!(pace, None, "drawn straight, as before");
            let (said, _, pace) = draw(Level::Half, Cap::Automatic, multiview);
            assert_eq!(
                said.as_deref(),
                Some("Preview at 5 fps, half size, to keep the displays smooth")
            );
            let pace = pace.unwrap();
            assert_eq!(pace.scale, 0.5);
            assert!(!pace.hold);
            assert!((pace.every.as_secs_f64() - 0.2).abs() < 1e-6);
            let (said, _, pace) = draw(Level::Paused, Cap::Automatic, multiview);
            assert_eq!(
                said.as_deref(),
                Some("Previews paused to protect the displays")
            );
            assert!(pace.unwrap().hold);
            let (said, _, pace) = draw(Level::Full, Cap::Fps30, multiview);
            assert_eq!(
                said.as_deref(),
                Some("Preview at 30 fps (this computer's setting)")
            );
            assert_eq!(pace.unwrap().scale, 1.0);
        }
    }

    #[test]
    fn the_editor_view_shows_the_picture_through_the_governor_and_folds_it_away() {
        use crate::dock::EDITOR_PREVIEW;
        use crate::preview_pace::PreviewId;
        let mut show = Show::default();
        let mut e = Engine::for_tests();
        let mut st = UiState {
            previews: vec![preview(1)],
            ..UiState::default()
        };
        st.prefs.new_layout = true;
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut frame = |st: &mut UiState, show: &mut Show, events: Vec<egui::Event>| {
            t += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| draw(ui, show, &mut e, st));
            o.textures_delta.clear();
        };
        for _ in 0..3 {
            frame(&mut st, &mut show, vec![]);
        }
        assert_eq!(st.modern_view, modern::View::Editor);
        assert!(
            st.preview_governor
                .asked
                .borrow()
                .contains(&PreviewId::Single(EDITOR_PREVIEW)),
            "the Editor's picture asks the governor"
        );
        // Its picture sits in the side panel, above what is playing, and is
        // no taller than half the window.
        let pic = ctx
            .data(|d| d.get_temp::<Rect>(test_key("preview_picture", EDITOR_PREVIEW)))
            .expect("the picture was drawn");
        assert!(pic.left() > 640.0 && pic.height() < 380.0, "{pic:?}");
        // Folded away, it asks no more.
        let fold = ctx
            .data(|d| d.get_temp::<Rect>(egui::Id::new("editor_picture_fold")))
            .unwrap()
            .center();
        for ev in [
            egui::Event::PointerMoved(fold),
            egui::Event::PointerButton {
                pos: fold,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: fold,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ] {
            frame(&mut st, &mut show, vec![ev]);
        }
        assert!(st.prefs.editor_picture_folded);
        st.preview_governor.asked.borrow_mut().clear();
        for _ in 0..2 {
            frame(&mut st, &mut show, vec![]);
        }
        assert!(
            !st.preview_governor
                .asked
                .borrow()
                .contains(&PreviewId::Single(EDITOR_PREVIEW))
        );
    }

    #[test]
    fn the_status_bar_is_chips_that_fit_with_a_count_and_the_whole_message_on_hover() {
        let show = Show::default();
        let mut e = Engine::for_tests();
        e.ff = None;
        let long = "Cue 3.5 (Underscore): The requested audio device is not available. It may \
                    have been disconnected.";
        e.messages
            .push_back((std::time::Instant::now(), long.to_string()));
        let st = UiState {
            on_battery: true,
            ..UiState::default()
        };
        let (news, facts) = status_chips(&show, &e, &st);
        assert!(news.len() >= 3, "{news:?}");
        assert!(
            news.windows(2).all(|w| w[0].level >= w[1].level),
            "the most serious first: {news:?}"
        );
        // Each says a few words, and the whole of it on hover.
        assert!(news.iter().any(|c| c.full == long), "{news:?}");
        assert!(facts.iter().any(|c| c.short == "Unsaved show"));
        let ctx = egui::Context::default();
        for w in [1280.0, 900.0] {
            for _ in 0..2 {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 30.0))),
                    ..Default::default()
                };
                let mut o = ctx.run_ui(input, |ui| status_bar(ui, &show, &e, &st));
                o.textures_delta.clear();
            }
            let mut chips = ctx
                .data(|d| d.get_temp::<Vec<(String, Rect)>>(egui::Id::new("status_chips")))
                .expect("chips drawn");
            // The count of the messages first.
            let n: usize = chips[0].0.parse().expect("the count first");
            assert!(n >= news.len(), "{chips:?}");
            // Every chip inside the bar, none over another, each one line.
            chips.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
            for (name, r) in &chips {
                assert!(r.left() >= 0.0 && r.right() <= w + 0.5, "{name} at {r:?}");
                assert!(r.height() <= 22.0, "{name} at {r:?}");
            }
            for pair in chips.windows(2) {
                assert!(pair[0].1.right() <= pair[1].1.left() + 0.5, "{pair:?}");
            }
            // The show's name at the right.
            assert!(chips.iter().any(|(n, _)| n == "Unsaved show"));
        }
    }

    /// The status bar drawn `w` wide: the chips drawn (their words and rects).
    fn status_drawn(
        ctx: &egui::Context,
        show: &Show,
        e: &Engine,
        st: &UiState,
        w: f32,
    ) -> Vec<(String, Rect)> {
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 30.0))),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| status_bar(ui, show, e, st));
            o.textures_delta.clear();
        }
        let mut chips = ctx
            .data(|d| d.get_temp::<Vec<(String, Rect)>>(egui::Id::new("status_chips")))
            .expect("chips drawn");
        chips.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        for (name, r) in &chips {
            assert!(
                r.left() >= 0.0 && r.right() <= w + 0.5,
                "{w}: {name} at {r:?}"
            );
        }
        for pair in chips.windows(2) {
            assert!(pair[0].1.right() <= pair[1].1.left() + 0.5, "{w}: {pair:?}");
        }
        chips
    }

    #[test]
    fn the_status_bar_draws_every_problem_that_must_be_seen_when_narrow() {
        let show = Show::default();
        let mut e = Engine::for_tests();
        e.ff = None;
        let latest = "Cue 7: could not open its file, which was moved or renamed";
        e.messages
            .push_back((std::time::Instant::now(), latest.to_string()));
        let st = UiState {
            on_battery: true,
            keeping_awake: true,
            save_failed: Some("the disk is full".into()),
            ..UiState::default()
        };
        let (news, facts) = status_chips(&show, &e, &st);
        assert!(
            news.iter()
                .any(|c| c.short == "Save failed" && c.level == theme::Level::Error)
        );
        let ctx = egui::Context::default();
        for w in [1280.0, 700.0, 520.0, 400.0] {
            let chips = status_drawn(&ctx, &show, &e, &st, w);
            let drawn = |s: &str| {
                chips
                    .iter()
                    .any(|(n, r)| n == s && r.width() >= CHIP_LEAST - 1.0)
            };
            // The most serious, the latest message and the failed save: all drawn.
            assert!(drawn(&news[0].short), "{w}: {chips:?}");
            assert!(drawn(latest), "{w}: {chips:?}");
            assert!(drawn("Save failed"), "{w}: {chips:?}");
            // Something left out: the count is drawn, first.
            let all_drawn = news.iter().chain(&facts).all(|c| drawn(&c.short));
            if !all_drawn {
                assert!(
                    chips[0].0.parse::<usize>().is_ok(),
                    "{w}: no count: {chips:?}"
                );
            }
        }
    }

    #[test]
    fn a_lone_error_is_drawn_beside_show_mode_and_a_long_file_name_at_300() {
        let show = Show::default();
        let e = Engine::for_tests();
        // The one error: FFmpeg not found (the test engine has none).
        let st = UiState {
            show_mode: true,
            show_path: Some(PathBuf::from(
                "/shows/2026/the-winters-tale-touring-version-final-final-2.newq",
            )),
            ..UiState::default()
        };
        let (news, _) = status_chips(&show, &e, &st);
        assert_eq!(news.len(), 1, "{news:?}");
        let ctx = egui::Context::default();
        for w in [300.0, 420.0] {
            let chips = status_drawn(&ctx, &show, &e, &st, w);
            assert!(
                chips
                    .iter()
                    .any(|(n, r)| *n == news[0].short && r.width() >= CHIP_LEAST - 1.0),
                "{w}: {chips:?}"
            );
            assert!(
                chips.iter().any(|(n, _)| n == "Show mode"),
                "{w}: {chips:?}"
            );
        }
    }

    #[test]
    fn rows_held_back_by_the_governor_are_drawn_again_at_its_pace_and_never_while_paused() {
        use crate::preview_pace::Level;
        let mut show = Show::default();
        let c = show.make_cue(CueType::Audio, Some(PathBuf::from("/nowhere/x.wav")), 0);
        show.cues.push(c);
        let again = |level: Level| {
            let mut e = Engine::for_tests();
            let mut st = UiState::default();
            st.cue_media.enabled = true;
            st.preview_governor.force(level);
            let ctx = egui::Context::default();
            let mut said = None;
            for _ in 0..3 {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
                    ..Default::default()
                };
                let mut actions = Vec::new();
                let mut o = ctx.run_ui(input, |ui| {
                    cue_list(ui, &show, &mut e, &mut st, &mut actions)
                });
                o.textures_delta.clear();
                said = ctx.data(|d| {
                    d.get_temp::<Option<std::time::Duration>>(egui::Id::new("cue_media_again"))
                });
            }
            said.expect("the list was drawn")
        };
        // Paused: no repaint asked for it at all.
        assert_eq!(again(Level::Paused), None);
        // At a lower rate: drawn again when the previews are next due (the
        // row isn't left blank until the next input).
        let at_15 = again(Level::Fps15).expect("drawn again");
        assert!(at_15 >= std::time::Duration::from_millis(16), "{at_15:?}");
    }

    #[test]
    fn chips_that_must_be_seen_keep_their_room_whatever_comes_before() {
        // Three that must be seen, the first very wide, in little room.
        let widths = [270.0, 270.0, 270.0, 90.0];
        let forced = [true, true, true, false];
        let (plan, _) = plan_chips(&widths, &forced, 330.0);
        for k in 0..3 {
            let w = plan[k].unwrap_or(0.0);
            assert!(w >= CHIP_LEAST, "{k}: {plan:?}");
        }
        let sum: f32 = plan.iter().flatten().sum();
        assert!(sum <= 330.0 + 0.01, "{plan:?}");
        // With room, each whole.
        let (plan, all) = plan_chips(&widths, &forced, 1000.0);
        assert!(all, "{plan:?}");
        assert_eq!(plan[0], Some(270.0));
        // A lone one with too little room for any chip: not drawn, said so.
        let (plan, all) = plan_chips(&[200.0], &[true], 30.0);
        assert!(!all && plan[0].is_none());
    }

    #[test]
    fn a_group_childs_row_keeps_its_number_and_its_icon() {
        let mut show = Show::default();
        let mut g = show.make_cue(CueType::Group, None, 0);
        g.number = "10".into();
        let gid = g.id;
        show.cues.push(g);
        let mut child = show.make_cue(CueType::Video, None, 1);
        child.number = "100.5".into();
        child.parent = Some(gid);
        show.cues.push(child);
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        let ctx = egui::Context::default();
        let mut texts: Vec<(String, bool, Rect)> = Vec::new();
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(840.0, 400.0))),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut o = ctx.run_ui(input, |ui| {
                cue_list(ui, &show, &mut e, &mut st, &mut actions)
            });
            o.textures_delta.clear();
            texts = o
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_string(),
                        t.galley.elided,
                        t.visual_bounding_rect(),
                    )),
                    _ => None,
                })
                .collect();
        }
        let cols = ctx
            .data(|d| d.get_temp::<Vec<(f32, f32)>>(egui::Id::new("cue_cols")))
            .expect("the columns");
        let inside =
            |r: &Rect, col: usize| r.left() >= cols[col].0 - 0.5 && r.right() <= cols[col].1 + 0.5;
        let number = texts
            .iter()
            .find(|(t, cut, _)| t == "100.5" && !cut)
            .unwrap_or_else(|| panic!("the child's number whole: {texts:?}"));
        assert!(
            inside(&number.2, COL_NUMBER),
            "{:?} in {:?}",
            number.2,
            cols[COL_NUMBER]
        );
        // The child's icon, whole and inside its own column (clear of the
        // pictures' column painted after it).
        let icon = CueType::Video.icon();
        let icons: Vec<&(String, bool, Rect)> =
            texts.iter().filter(|(t, _, _)| t == icon).collect();
        assert_eq!(icons.len(), 1, "{texts:?}");
        assert!(!icons[0].1, "cut: {texts:?}");
        assert!(
            inside(&icons[0].2, COL_ICON),
            "{:?} in {:?}",
            icons[0].2,
            cols[COL_ICON]
        );
    }

    #[test]
    fn a_rows_progress_fills_by_its_time_and_an_open_ended_cue_pulses_gently() {
        let part = |status: CueStatus| row_progress(&status, 0.0);
        assert_eq!(
            part(CueStatus::Playing {
                elapsed: 2.0,
                duration: Some(8.0)
            }),
            RowProgress::Part {
                frac: 0.25,
                waiting: false
            }
        );
        assert_eq!(
            part(CueStatus::PreWait {
                remaining: 1.0,
                total: 4.0
            }),
            RowProgress::Part {
                frac: 0.75,
                waiting: true
            }
        );
        // Past its end, or with a length of nothing: full, never more.
        assert_eq!(
            part(CueStatus::Playing {
                elapsed: 9.0,
                duration: Some(0.0)
            }),
            RowProgress::Part {
                frac: 1.0,
                waiting: false
            }
        );
        assert_eq!(part(CueStatus::Idle), RowProgress::Idle);
        // No end: the whole row, rising and falling within gentle bounds.
        let glows: Vec<f32> = (0..48)
            .map(|k| {
                match row_progress(
                    &CueStatus::Playing {
                        elapsed: 3.0,
                        duration: None,
                    },
                    k as f64 * PULSE_SECS / 48.0,
                ) {
                    RowProgress::Open { glow } => glow,
                    other => panic!("{other:?}"),
                }
            })
            .collect();
        let (lo, hi) = glows
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), g| (l.min(*g), h.max(*g)));
        assert!(lo >= 0.2 && hi <= 0.6 && hi - lo > 0.15, "{lo} {hi}");
    }

    #[test]
    fn the_cue_lists_columns_fill_its_width_and_give_the_names_the_most() {
        for total in [600.0, 840.0, 1000.0, 1640.0] {
            for media in [true, false] {
                let cols = list_columns(total, media);
                let sum: f32 = cols.iter().map(|c| c.1).sum();
                if total >= 760.0 {
                    assert!((sum - total).abs() < 0.5, "{total} {media}: {sum}");
                }
                assert!(cols[COL_NAME].1 >= cols[COL_TARGET].1, "{total}: {cols:?}");
                assert!(cols[COL_TARGET].1 >= 100.0);
                assert_eq!(cols[COL_MEDIA].1 > 0.0, media);
            }
            // Hiding the pictures gives their width to the names and targets.
            let shown = list_columns(total, true);
            let hidden = list_columns(total, false);
            assert!(
                hidden[COL_NAME].1 + hidden[COL_TARGET].1
                    >= shown[COL_NAME].1 + shown[COL_TARGET].1 - 0.5
            );
        }
    }

    #[test]
    fn previews_switched_off_draw_nothing_and_say_so_with_a_way_back() {
        use crate::preview_pace::PreviewId;
        for multiview in [false, true] {
            let mut st = UiState {
                previews: (1..=3).map(preview).collect(),
                ..UiState::default()
            };
            st.prefs.previews_off = true;
            st.layout.preview_mut(0).mode = mode_of(multiview);
            let ctx = egui::Context::default();
            let mut show = Show::default();
            let pane = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 900.0));
            // Where the button is, from the first frame.
            let mut button: Option<Rect> = None;
            for n in 0..6 {
                let mut input = RawInput {
                    screen_rect: Some(pane),
                    time: Some(n as f64 * 0.1),
                    ..Default::default()
                };
                if let Some(r) = button.filter(|_| n == 2 || n == 3) {
                    let at = r.center();
                    input.events.push(egui::Event::PointerMoved(at));
                    input.events.push(egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: n == 2,
                        modifiers: Default::default(),
                    });
                }
                let mut o = ctx.run_ui(input, |ui| {
                    output_previews(ui, &mut show, &mut st, true, 0);
                });
                o.textures_delta.clear();
                if button.is_none() {
                    // No preview asked for a picture: none is drawn.
                    assert!(st.preview_governor.asked.borrow().is_empty());
                    let words = format!("{:?}", o.shapes);
                    assert!(
                        words.contains(crate::preview_pace::OFF_WORDS),
                        "{multiview}"
                    );
                    button = o.shapes.iter().find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == "Turn previews on" => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    });
                    assert!(button.is_some(), "the button is there");
                }
            }
            // The button turned them on, and the pane drew its pictures again.
            assert!(!st.prefs.previews_off, "{multiview}");
            assert!(
                st.preview_governor
                    .asked
                    .borrow()
                    .iter()
                    .any(|id| matches!(id, PreviewId::Single(0) | PreviewId::Tile(0, _)))
            );
        }
    }

    /// Draw preview hosts `hosts` side by side in one window (as two panes of
    /// the dock), `frames` times; the mode each showed.
    fn two_panes(
        st: &mut UiState,
        show: &mut Show,
        hosts: &[u8],
        frames: usize,
    ) -> (egui::Context, Vec<crate::dock::PreviewMode>) {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0));
        let w = screen.width() / hosts.len() as f32;
        for n in 0..frames {
            let input = RawInput {
                screen_rect: Some(screen),
                time: Some(1.0 + n as f64 * 0.01),
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                for (k, host) in hosts.iter().enumerate() {
                    let pane = Rect::from_min_size(pos2(k as f32 * w, 0.0), vec2(w, 760.0));
                    let mut pane_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(pane)
                            .id_salt(("pane", *host)),
                    );
                    pane_ui.set_clip_rect(pane);
                    egui::ScrollArea::vertical()
                        .id_salt(("pane_scroll", *host))
                        .auto_shrink([false, false])
                        .show(&mut pane_ui, |ui| {
                            output_previews(ui, show, st, true, *host)
                        });
                }
            });
            o.textures_delta.clear();
        }
        let modes = hosts
            .iter()
            .map(|h| {
                ctx.data(|d| d.get_temp::<crate::dock::PreviewMode>(test_key("preview_mode", *h)))
                    .expect("the pane was drawn")
            })
            .collect();
        (ctx, modes)
    }

    #[test]
    fn two_previews_have_their_own_modes_slots_and_pace_and_both_give_way() {
        use crate::dock::{Pane, PreviewMode};
        use crate::preview_pace::{Level, PreviewId};
        let mut st = UiState {
            previews: (1..=3).map(preview).collect(),
            ..UiState::default()
        };
        assert_eq!(st.layout.new_preview(), Some(Pane::Preview(1)));
        st.note_preview_panes();
        assert_eq!(st.preview_panes_open, vec![0, 1]);
        st.layout.preview_mut(0).output = Some(OutputId(2));
        st.layout.preview_mut(1).mode = PreviewMode::Multiview;
        st.preview_governor.force(Level::Half);
        let mut show = Show::default();
        let (ctx, modes) = two_panes(&mut st, &mut show, &[0, 1], 2);
        assert_eq!(modes, vec![PreviewMode::Single, PreviewMode::Multiview]);
        // The first shows its own output; the second every output in tiles.
        let tiles = ctx
            .data(|d| d.get_temp::<Vec<(u8, Option<OutputId>)>>(test_key("multiview_slots", 1)))
            .unwrap();
        assert_eq!(tiles.len(), 3);
        assert!(ctx.data(|d| d.get_temp::<Rect>(test_key("preview_picture", 0)).is_some()));
        assert!(ctx.data(|d| d.get_temp::<Rect>(test_key("preview_picture", 1)).is_none()));
        // Each asked the one governor with its own ids...
        let asked: HashSet<PreviewId> =
            st.preview_governor.asked.borrow().iter().copied().collect();
        let mut want: HashSet<PreviewId> = (0..3).map(|n| PreviewId::Tile(1, n)).collect();
        want.insert(PreviewId::Single(0));
        assert_eq!(asked, want);
        // ...and both give way: half size, five a second.
        for id in [PreviewId::Single(0), PreviewId::Tile(1, 0)] {
            let pace = preview_pace(&st, id, 1).expect("paced");
            assert_eq!(pace.scale, 0.5, "{id:?}");
            assert!((pace.every.as_secs_f64() - 0.2).abs() < 1e-6, "{id:?}");
        }
        // Their slots are their own, not one another's.
        let mut slots: HashSet<usize> = (0..3)
            .map(|n| crate::gpu::Slot::tile(1, n).index())
            .collect();
        assert!(slots.insert(crate::gpu::Slot::single(0).index()));
        // The mode is changed in its header (the second's switch to 3D: the
        // placeholder until the stage is drawn).
        st.layout.preview_mut(1).mode = PreviewMode::Stage;
        let (_, modes) = two_panes(&mut st, &mut show, &[0, 1], 2);
        assert_eq!(modes, vec![PreviewMode::Single, PreviewMode::Stage]);
        assert!(st.preview_stage.contains_key(&1), "its own 3D view state");
        // Corners being edited: the first pane shows that output, the other
        // keeps its own mode.
        st.layout.preview_mut(0).mode = PreviewMode::Multiview;
        st.layout.preview_mut(1).mode = PreviewMode::Multiview;
        st.geometry_edit = Some(OutputId(3));
        let (_, modes) = two_panes(&mut st, &mut show, &[0, 1], 2);
        assert_eq!(modes, vec![PreviewMode::Single, PreviewMode::Multiview]);
        assert_eq!(
            st.layout.preview(0).mode,
            PreviewMode::Multiview,
            "its own mode is kept for after"
        );
        // The first pane behind another tab: the second, in sight, lines them up.
        let first = st.layout.dock.find_tab(&Pane::Preview(0)).unwrap();
        st.layout
            .dock
            .set_focused_node_and_surface(egui_dock::NodePath {
                surface: first.surface,
                node: first.node,
            });
        st.layout.dock.push_to_focused_leaf(Pane::Cart);
        st.note_preview_panes();
        assert_eq!(st.preview_panes_seen, vec![1]);
        let (_, modes) = two_panes(&mut st, &mut show, &[1], 2);
        assert_eq!(modes, vec![PreviewMode::Single]);
        st.layout.close(Pane::Cart);
        // In the new interface the dock isn't drawn: a preview in a window of
        // its own lines them up, else the Operator view's.
        st.prefs.new_layout = true;
        st.note_preview_panes();
        assert!(st.preview_panes_seen.is_empty());
        assert_eq!(corner_host(&st), crate::dock::OPERATOR_PREVIEW);
        st.layout.pop_out(Pane::Preview(1));
        st.note_preview_panes();
        assert_eq!(corner_host(&st), 1);
        st.layout.dock_back(Pane::Preview(1));
        st.prefs.new_layout = false;
        st.note_preview_panes();
        assert_eq!(corner_host(&st), 0);
        st.geometry_edit = None;
        // Closed (by its tab's button, which the layout isn't told of): its
        // settings, its 3D view and the governor's times for it go.
        st.layout.preview_mut(1).mode = PreviewMode::Stage;
        two_panes(&mut st, &mut show, &[0, 1], 1);
        let path = st.layout.dock.find_tab(&Pane::Preview(1)).unwrap();
        st.layout.dock.remove_tab(path);
        st.note_preview_panes();
        assert_eq!(st.preview_panes_open, vec![0]);
        assert!(!st.layout.previews.contains_key(&1));
        assert!(!st.preview_stage.contains_key(&1));
        // (Keeping only the closed pane's times leaves none: it had none left.)
        assert!(st.preview_governor.known() > 0, "the first pane's are kept");
        st.preview_governor.retain_hosts(|h| h == 1);
        assert_eq!(st.preview_governor.known(), 0);
        // A new one takes the free number, afresh.
        assert_eq!(st.layout.new_preview(), Some(Pane::Preview(1)));
        assert_eq!(st.layout.preview(1).mode, PreviewMode::Single);
    }

    #[test]
    fn a_preview_with_one_output_keeps_its_multiview_mode_for_when_there_are_more() {
        use crate::dock::PreviewMode;
        let mut st = UiState {
            previews: vec![preview(1)],
            ..UiState::default()
        };
        st.layout.preview_mut(0).mode = PreviewMode::Multiview;
        let mut show = Show::default();
        let (_, modes) = two_panes(&mut st, &mut show, &[0], 2);
        assert_eq!(modes, vec![PreviewMode::Single]);
        assert_eq!(st.layout.preview(0).mode, PreviewMode::Multiview);
        st.previews.push(preview(2));
        let (_, modes) = two_panes(&mut st, &mut show, &[0], 2);
        assert_eq!(modes, vec![PreviewMode::Multiview]);
        // No outputs at all: the header is there (to choose 3D), nothing else.
        st.previews.clear();
        let (ctx, modes) = two_panes(&mut st, &mut show, &[0], 2);
        assert_eq!(modes, vec![PreviewMode::Single]);
        assert!(ctx.data(|d| d.get_temp::<Rect>(test_key("preview_picture", 0)).is_none()));
    }

    #[test]
    fn the_mode_switch_in_the_header_changes_the_mode() {
        use crate::dock::PreviewMode;
        let mut st = UiState {
            previews: (1..=2).map(preview).collect(),
            ..UiState::default()
        };
        let mut show = Show::default();
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0));
        let mut frame = |st: &mut UiState, events: Vec<Event>, n: f64| {
            let input = RawInput {
                screen_rect: Some(screen),
                time: Some(1.0 + n * 0.05),
                events,
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| output_previews(ui, &mut show, st, true, 0));
            o.textures_delta.clear();
        };
        frame(&mut st, vec![], 0.0);
        // Click each segment in turn, where it was drawn.
        for (k, want) in [
            PreviewMode::Multiview,
            PreviewMode::Stage,
            PreviewMode::Single,
        ]
        .into_iter()
        .enumerate()
        {
            let rect = ctx
                .data(|d| d.get_temp::<Vec<Rect>>(test_key("preview_switch", 0)))
                .expect("the switch was drawn");
            let i = PreviewMode::ALL.iter().position(|m| *m == want).unwrap();
            let p = rect[i].center();
            let n = 1.0 + k as f64 * 3.0;
            frame(&mut st, vec![Event::PointerMoved(p)], n);
            frame(
                &mut st,
                vec![Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }],
                n + 1.0,
            );
            frame(
                &mut st,
                vec![Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
                n + 2.0,
            );
            assert_eq!(st.layout.preview(0).mode, want);
        }
        // And "+" asks for another preview, made after the frame.
        let plus = ctx
            .data(|d| d.get_temp::<Rect>(test_key("preview_plus", 0)))
            .unwrap()
            .center();
        for (n, pressed) in [(20.0, None), (21.0, Some(true)), (22.0, Some(false))] {
            let events = match pressed {
                None => vec![Event::PointerMoved(plus)],
                Some(pressed) => vec![Event::PointerButton {
                    pos: plus,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
            };
            frame(&mut st, events, n);
        }
        assert!(st.want_new_preview);
    }

    fn text_of(layout: &crate::dock::Layout) -> String {
        serde_json::to_string(layout).unwrap()
    }

    #[test]
    fn the_old_multiview_setting_becomes_the_previews_mode_once() {
        use crate::dock::{Layout, OPERATOR_PREVIEW, PreviewMode};
        let dir = std::env::temp_dir().join(format!("newq_prefs_mv_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // What 0.24 wrote with the Multiview button on.
        std::fs::write(
            dir.join("prefs.json"),
            r#"{"multiview":true,"hw_decode":true}"#,
        )
        .unwrap();
        let mut prefs = crate::prefs::Prefs::load(&dir);
        assert!(
            prefs.multiview && prefs.hw_decode,
            "an old file still loads"
        );
        let mut layout = Layout::default();
        assert!(layout.take_old_multiview(prefs.multiview));
        assert_eq!(layout.preview(0).mode, PreviewMode::Multiview);
        assert_eq!(
            layout.preview(OPERATOR_PREVIEW).mode,
            PreviewMode::Multiview
        );
        // Written on while the first pane shows the multiview, so 0.24 keeps
        // it; and taken only once per layout, so it never overrules a mode
        // chosen since.
        assert!(layout.old_multiview());
        prefs.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join("prefs.json")).unwrap();
        assert!(text.contains("\"multiview\":true"), "{text}");
        layout.preview_mut(0).mode = PreviewMode::Single;
        let text = serde_json::to_string(&layout).unwrap();
        let mut layout = Layout::from_json(&text).unwrap();
        assert!(!layout.take_old_multiview(true), "taken already");
        assert_eq!(layout.preview(0).mode, PreviewMode::Single);
        assert!(!layout.old_multiview());
        prefs.multiview = layout.old_multiview();
        prefs.save(&dir).unwrap();
        let text = std::fs::read_to_string(dir.join("prefs.json")).unwrap();
        assert!(!text.contains("multiview"), "{text}");
        let again = crate::prefs::Prefs::load(&dir);
        assert!(!again.multiview && again.hw_decode);
        // A layout 0.24 wrote (without the mark) takes its setting again.
        let mut old: serde_json::Value = serde_json::from_str(&text_of(&layout)).unwrap();
        old.as_object_mut().unwrap().remove("took_multiview");
        old.as_object_mut().unwrap().remove("previews");
        let mut layout = Layout::from_json(&old.to_string()).unwrap();
        assert!(layout.take_old_multiview(true));
        assert_eq!(layout.preview(0).mode, PreviewMode::Multiview);
        // A mode already kept is not overruled, and off takes nothing.
        let mut layout = Layout::default();
        layout.preview_mut(0).mode = PreviewMode::Stage;
        layout.take_old_multiview(true);
        assert_eq!(layout.preview(0).mode, PreviewMode::Stage);
        let mut layout = Layout::default();
        assert!(layout.take_old_multiview(false), "marked as taken");
        assert!(layout.previews.is_empty());
        assert!(!layout.take_old_multiview(true));
        assert!(layout.previews.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_interfaces_draw_two_previews_and_one_in_a_window_of_its_own() {
        use crate::dock::{OPERATOR_PREVIEW, Pane, PreviewMode};
        let (mut show, mut e, mut st) = running();
        st.previews = (1..=3).map(preview).collect();
        let second = st.layout.new_preview().unwrap();
        st.layout.preview_mut(1).mode = PreviewMode::Multiview;
        let screen = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 760.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let drew = |ctx: &egui::Context, host: u8| {
            ctx.data(|d| d.get_temp::<PreviewMode>(test_key("preview_mode", host)))
        };
        // The classic window: both panes, side by side.
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(screen(), |ui| draw(ui, &mut show, &mut e, &mut st));
            out.textures_delta.clear();
        }
        assert_eq!(drew(&ctx, 0), Some(PreviewMode::Single));
        assert_eq!(drew(&ctx, 1), Some(PreviewMode::Multiview));
        // The second popped out: drawn in its window, in its mode.
        apply(Action::PopOut(second), &mut show, &mut e, &mut st);
        let window = egui::Context::default();
        for _ in 0..2 {
            let mut out = window.run_ui(screen(), |ui| {
                draw_popout(ui, second, &mut show, &mut e, &mut st)
            });
            out.textures_delta.clear();
        }
        assert_eq!(drew(&window, 1), Some(PreviewMode::Multiview));
        // The Window menu's New preview makes a third.
        apply(Action::NewPreview, &mut show, &mut e, &mut st);
        assert_eq!(st.layout.preview_panes(), vec![0, 1, 2]);
        assert!(st.layout.is_docked(Pane::Preview(2)));
        // The new interface: the Operator view's preview is its own, and a
        // new preview there opens in a window of its own.
        st.prefs.new_layout = true;
        st.modern_view = modern::View::Operator;
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut out = ctx.run_ui(screen(), |ui| draw(ui, &mut show, &mut e, &mut st));
            out.textures_delta.clear();
        }
        assert_eq!(drew(&ctx, OPERATOR_PREVIEW), Some(PreviewMode::Single));
        apply(Action::NewPreview, &mut show, &mut e, &mut st);
        assert!(st.layout.is_popped_out(Pane::Preview(3)));
    }

    #[test]
    fn the_multiview_cannot_be_rearranged_while_locked() {
        use crate::multiview::{Layout, Shape};
        // A test's copy of the show, and show mode.
        for (test_locked, show_mode) in [(true, false), (false, true)] {
            let mut st = UiState {
                previews: (1..=4).map(preview).collect(),
                test_locked,
                show_mode,
                ..UiState::default()
            };
            st.layout.preview_mut(0).mode = mode_of(true);
            let ids: Vec<OutputId> = (1..=4).map(OutputId).collect();
            let layout = Layout::new(Shape::Grid { cols: 2, rows: 2 }, &ids);
            let mut show = Show {
                multiview: Some(layout.clone()),
                ..Show::default()
            };
            let pane = Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 900.0));
            let (_, tiles, _) = layout_frames(&mut st, &mut show, pane, still(2));
            let mut frames = still(1);
            frames.extend(drag_events(tiles[0].1.center(), tiles[3].1.center()));
            layout_frames(&mut st, &mut show, pane, frames);
            assert_eq!(
                show.multiview,
                Some(layout),
                "test {test_locked} show {show_mode}"
            );
        }
    }

    /// Run frames of the Active panel under `events` (with Shift held if
    /// asked); the bottom of the panel and every action it asked for.
    fn panel_frames(
        show: &Show,
        engine: &Engine,
        st: &mut UiState,
        shift: bool,
        mut frames: Vec<Vec<Event>>,
    ) -> (Rect, Vec<Action>) {
        let ctx = egui::Context::default();
        let mut all = Vec::new();
        let mut area = Rect::NOTHING;
        frames.insert(0, vec![]);
        for (n, events) in frames.into_iter().enumerate() {
            let shift_held = shift && n == 0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                time: Some(1.0 + n as f64 * 0.01),
                events: shift_held
                    .then_some(Event::ModifiersChanged(egui::Modifiers::SHIFT))
                    .into_iter()
                    .chain(events)
                    .collect(),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut o = ctx.run_ui(input, |ui| {
                active_panel(ui, show, engine, st, &mut actions);
                area = ui.min_rect();
            });
            o.textures_delta.clear();
            all.extend(actions);
        }
        (area, all)
    }

    fn seeks(actions: &[Action]) -> Vec<(u64, f64)> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Seek(i, t) => Some((*i, *t)),
                _ => None,
            })
            .collect()
    }

    /// A show with `n` ten second stills playing, or None to skip.
    fn playing_stills(n: usize) -> Option<(Show, Engine)> {
        let (ff, img) = crate::media::test_media("color_red.png")?;
        let mut show = Show::default();
        for k in 0..n {
            let mut c = show.make_cue(CueType::Image, Some(img.clone()), k);
            c.kind.media_mut().unwrap().end = Some(10.0);
            c.kind.media_mut().unwrap().transition = Transition::FadeIn;
            show.cues.push(c);
        }
        let mut engine = Engine::for_tests();
        engine.ff = Some(ff);
        engine.playhead = Some(show.cues[0].id);
        for _ in 0..n {
            engine.go(&show);
        }
        let t0 = std::time::Instant::now();
        while engine.active.len() < n || !engine.active.iter().all(|a| a.started) {
            assert!(t0.elapsed().as_secs() < 10, "the stills never loaded");
            std::thread::sleep(std::time::Duration::from_millis(5));
            engine.tick(&show, 0.005);
        }
        Some((show, engine))
    }

    /// The bar of the `k`th active cue (newest first, as listed), found from
    /// the bottom of the panel: each cue takes the same height.
    fn bar_y(area: Rect, listed_from_bottom: usize, rows: usize) -> f32 {
        let per = (area.height() - 24.0) / rows as f32;
        area.bottom() - 4.0 - 9.0 - per * listed_from_bottom as f32
    }

    #[test]
    fn dragging_a_progress_bar_jumps_that_cue() {
        let Some((show, engine)) = playing_stills(1) else {
            return;
        };
        let instance = engine.active[0].instance;
        let mut st = UiState::default();
        let (area, none) = panel_frames(&show, &engine, &mut st, false, vec![vec![], vec![]]);
        assert!(none.is_empty(), "looking asks for nothing");
        let y = bar_y(area, 0, 1);
        let at = |f: f32| pos2(area.left() + f * area.width(), y);
        // Press near the start, drag to the middle, let go there.
        let (_, acts) = panel_frames(
            &show,
            &engine,
            &mut st,
            false,
            vec![
                vec![Event::PointerMoved(at(0.1))],
                vec![button(at(0.1), true)],
                vec![Event::PointerMoved(at(0.5))],
                vec![Event::PointerMoved(at(0.5)), button(at(0.5), false)],
                vec![],
            ],
        );
        let asked = seeks(&acts);
        assert!(!asked.is_empty(), "dragging moves the cue");
        assert!(asked.iter().all(|(i, _)| *i == instance));
        let last = asked.last().unwrap().1;
        assert!((4.0..6.0).contains(&last), "the last ask was {last}");
    }

    #[test]
    fn shift_dragging_moves_every_cue_by_the_same_amount() {
        let Some((show, mut engine)) = playing_stills(2) else {
            return;
        };
        // One is two seconds further on than the other.
        engine.active[0].elapsed = 5.0;
        engine.active[1].elapsed = 3.0;
        let (a, b) = (engine.active[0].instance, engine.active[1].instance);
        let mut st = UiState::default();
        let (area, _) = panel_frames(&show, &engine, &mut st, true, vec![vec![]]);
        // Listed newest first, so the second is the top bar and the first the bottom one.
        let y = bar_y(area, 0, 2);
        let at = |f: f32| pos2(area.left() + f * area.width(), y);
        // Grab the first cue's bar (at 5 s of 10) and drag it 2 s on.
        let (_, acts) = panel_frames(
            &show,
            &engine,
            &mut st,
            true,
            vec![
                vec![Event::PointerMoved(at(0.5))],
                vec![button(at(0.5), true)],
                vec![Event::PointerMoved(at(0.7))],
                vec![Event::PointerMoved(at(0.7)), button(at(0.7), false)],
                vec![],
            ],
        );
        let last = |inst: u64| {
            seeks(&acts)
                .into_iter()
                .rev()
                .find(|(i, _)| *i == inst)
                .map(|(_, t)| t)
        };
        let (ta, tb) = (
            last(a).expect("the grabbed one"),
            last(b).expect("the other"),
        );
        assert!((ta - 7.0).abs() < 0.3, "grabbed one went to {ta}");
        assert!((tb - 5.0).abs() < 0.3, "the other went to {tb}");
        assert!(((ta - 5.0) - (tb - 3.0)).abs() < 0.05, "by the same amount");
    }

    #[test]
    fn scrolling_over_a_bar_moves_that_cue_and_shift_scrolling_moves_all() {
        let Some((show, mut engine)) = playing_stills(2) else {
            return;
        };
        engine.active[0].elapsed = 5.0;
        engine.active[1].elapsed = 5.0;
        let (a, b) = (engine.active[0].instance, engine.active[1].instance);
        let scroll = |shift: bool| {
            let mut st = UiState::default();
            let (area, _) = panel_frames(&show, &engine, &mut st, shift, vec![vec![]]);
            let y = bar_y(area, 0, 2);
            let over = pos2(area.center().x, y);
            let mut frames = vec![vec![Event::PointerMoved(over)]];
            for _ in 0..8 {
                frames.push(vec![Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, 40.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: Default::default(),
                }]);
            }
            frames.extend(vec![vec![]; 40]);
            let (_, acts) = panel_frames(&show, &engine, &mut st, shift, frames);
            seeks(&acts)
        };
        // The bar under the pointer is the first cue's (the listing is newest first).
        let plain = scroll(false);
        assert!(plain.iter().all(|(i, _)| *i == a), "{plain:?}");
        assert!(plain.last().unwrap().1 > 5.5, "scrolled on: {plain:?}");
        let all = scroll(true);
        assert!(all.iter().any(|(i, _)| *i == a) && all.iter().any(|(i, _)| *i == b));
    }

    #[test]
    fn nothing_playing_means_nothing_to_scrub() {
        let show = Show::default();
        let engine = Engine::for_tests();
        let mut st = UiState::default();
        let (_, acts) = panel_frames(&show, &engine, &mut st, false, vec![vec![]]);
        assert!(seeks(&acts).is_empty() && st.scrubs.is_empty());
    }

    fn monitor(name: &str, model: Option<&str>) -> MonitorInfo {
        MonitorInfo {
            name: name.into(),
            model: model.map(str::to_string),
            hardware: None,
            size: (1920, 1080),
            refresh_hz: None,
            primary: false,
            basic_driver: false,
        }
    }

    #[test]
    fn displays_are_called_what_they_are_when_the_system_says() {
        let st = UiState {
            monitors: vec![
                monitor("Monitor #1234", Some("Built-in Retina Display")),
                monitor("Monitor #5678", Some("SAMSUNG")),
                monitor("\\\\.\\DISPLAY3", None),
            ],
            ..Default::default()
        };
        assert!(monitor_label(&st, 0).starts_with("1: Built-in Retina Display ("));
        assert!(monitor_label(&st, 1).starts_with("2: SAMSUNG ("));
        assert!(
            monitor_label(&st, 2).starts_with("3: \\\\.\\DISPLAY3 ("),
            "no model known: the system's name"
        );
    }

    #[test]
    fn the_displays_panels_draw_and_say_why_a_display_is_not_showing() {
        let mut show = Show::default();
        let a = show.outputs[0].id;
        let b = show.add_display();
        let c = show.add_display();
        let sub = show.add_sub_display(a);
        show.outputs[0].name = "Stage TV".into();
        show.outputs[0].monitor = Some(DisplayRef {
            name: "SAMSUNG".into(),
            index: 1,
            hardware: None,
        });
        show.outputs[1].monitor = Some(DisplayRef {
            name: "Laptop".into(),
            index: 0,
            hardware: None,
        });
        let mut st = UiState {
            monitors: vec![
                monitor("Laptop", None),
                monitor("Monitor #2", Some("SAMSUNG")),
            ],
            ..Default::default()
        };
        st.display_states.insert(a, DisplayState::Connected(1));
        st.display_states
            .insert(b, DisplayState::OnMainWindowDisplay(0));
        st.display_states.insert(c, DisplayState::Unassigned);
        st.sub_monitors.insert(sub, 1);
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 900.0))),
            time: Some(1.0),
            ..Default::default()
        };
        // A pattern other than the default, on, on a display and a sub display.
        show.outputs[0].pattern = PatternKind::Circles;
        show.outputs[0].test_pattern = true;
        let sub_idx = show
            .outputs
            .iter()
            .position(|o| o.is_sub_display())
            .unwrap();
        show.outputs[sub_idx].pattern = PatternKind::Focus;
        let mut actions = Vec::new();
        let mut engine = Engine::for_tests();
        let mut out = ctx.run_ui(input, |ui| {
            displays_panel(ui, &mut show, &mut engine, &st, &mut actions);
            sub_displays_panel(ui, &mut show, &st, &mut actions);
        });
        out.textures_delta.clear();
        assert!(out.shapes.len() > 20 && actions.is_empty());

        // What each display says about itself, by what it is attached to.
        let status = |st: &UiState, id| {
            let o = show.output(id).unwrap();
            display_status(o, st).0
        };
        assert!(status(&st, a).starts_with("Connected"));
        st.display_states.insert(a, DisplayState::Missing);
        let gone = status(&st, a);
        assert!(
            gone.contains("SAMSUNG isn't connected") && gone.contains("keeps playing"),
            "{gone}"
        );
        assert!(status(&st, b).contains("main window is on"));
        assert!(status(&st, c).contains("Not assigned"));
    }

    /// What the keyboard asks for in the last of these frames of events. (egui
    /// decides for itself whether a key event is a repeat, from whether the
    /// key was already down, so a repeat needs a press before it.)
    fn keyboard_asks(frames: Vec<Vec<Event>>) -> Vec<Action> {
        let ctx = egui::Context::default();
        let (show, st) = (Show::default(), UiState::default());
        let mut actions = Vec::new();
        for (n, events) in frames.into_iter().enumerate() {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(1.0 + n as f64 * 0.03),
                events,
                ..Default::default()
            };
            actions.clear();
            let mut out = ctx.run_ui(input, |ui| keyboard(ui.ctx(), &show, &st, &mut actions));
            out.textures_delta.clear();
        }
        actions
    }

    fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn holding_a_key_does_not_repeat_its_action() {
        let go = |a: &[Action]| {
            a.iter()
                .filter(|a| matches!(a, Action::Go | Action::Space(_)))
                .count()
        };
        let panic = |a: &[Action]| a.iter().filter(|a| matches!(a, Action::Panic)).count();
        let down = |a: &[Action]| {
            a.iter()
                .filter(|a| matches!(a, Action::SelectRelative(1)))
                .count()
        };
        // The first frame of a press acts; the frames of it being held don't.
        assert_eq!(go(&keyboard_asks(vec![vec![press(Key::Space)]])), 1);
        let held = |key| {
            vec![
                vec![press(key)],
                vec![press(key)], // a repeat, since the key is still down
                vec![press(key)],
            ]
        };
        assert_eq!(go(&keyboard_asks(held(Key::Space))), 0);
        assert_eq!(panic(&keyboard_asks(held(Key::Escape))), 0);
        // Let go and press again: that is a new press.
        assert_eq!(
            go(&keyboard_asks(vec![
                vec![press(Key::Space)],
                vec![release(Key::Space)],
                vec![press(Key::Space)],
            ])),
            1
        );
        // Moving down the list is meant to repeat.
        assert_eq!(down(&keyboard_asks(held(Key::ArrowDown))), 1);
    }

    /// A dialog that stays open until `release` is sent, then answers with it.
    fn blocked_dialog() -> (
        std::sync::mpsc::Sender<Option<PathBuf>>,
        impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) {
        let (release, wait) = std::sync::mpsc::channel::<Option<PathBuf>>();
        (release, move || wait.recv().ok().flatten())
    }

    fn poll_until_answered(show: &Show, st: &mut UiState) -> Vec<Action> {
        let ctx = egui::Context::default();
        let t0 = std::time::Instant::now();
        loop {
            let mut actions = Vec::new();
            poll_dialog(&ctx, show, st, &mut actions);
            if st.dialog.is_none() {
                return actions;
            }
            assert!(t0.elapsed().as_secs() < 10, "the dialog never answered");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Where the text `words` was drawn in `out`.
    fn drawn_at(out: &egui::FullOutput, words: &str) -> Option<Rect> {
        out.shapes.iter().find_map(|c| match &c.shape {
            egui::epaint::Shape::Text(t) if t.galley.text() == words => {
                Some(t.galley.rect.translate(t.pos.to_vec2()))
            }
            _ => None,
        })
    }

    #[test]
    fn browse_for_a_recordings_folder_asks_on_a_thread_of_its_own() {
        use crate::show::{StreamKind, StreamOut};
        let mut show = Show::default();
        let id = show.outputs[0].id;
        show.outputs[0].stream = Some(StreamOut {
            enabled: true,
            kind: StreamKind::Record {
                folder: String::new(),
                codec: Default::default(),
                container: Default::default(),
                kbps: 16_000,
                area: None,
                audio: None,
            },
            ..StreamOut::default()
        });
        let mut c = show.make_cue(CueType::Wait, None, 0);
        if let CueKind::Wait(w) = &mut c.kind {
            w.duration = 5.0;
        }
        let wait = c.id;
        show.cues.push(c);
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        e.fire(&show, wait);
        // The display's Send out settings, clicked with the mouse.
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut frame = |show: &mut Show, e: &mut Engine, st: &UiState, events: Vec<Event>| {
            t += 1.0 / 60.0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    stream_editor(ui, &mut show.outputs[0], e, st, &[], &mut actions);
                });
            });
            out.textures_delta.clear();
            (out, actions)
        };
        let (out, _) = frame(&mut show, &mut e, &st, vec![]);
        let at = drawn_at(&out, "Browse…")
            .expect("a Browse… button")
            .center();
        let mut asked = Vec::new();
        for events in [
            vec![Event::PointerMoved(at)],
            vec![button(at, true)],
            vec![button(at, false)],
        ] {
            asked.extend(frame(&mut show, &mut e, &st, events).1);
        }
        // The click returns at once and asks for a dialog (one that waited
        // here, on the thread that runs the show, would freeze every picture).
        assert!(
            matches!(
                asked.as_slice(),
                [Action::AskFile(DialogFor::RecordFolder(o))] if *o == id
            ),
            "{} actions",
            asked.len()
        );
        // That dialog stays open while the show goes on.
        let (release, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::RecordFolder(id), ask);
        let mut actions = Vec::new();
        for _ in 0..5 {
            e.tick(&show, 0.1);
            poll_dialog(&ctx, &show, &mut st, &mut actions);
        }
        assert!(actions.is_empty());
        assert!(
            matches!(e.status(wait), crate::engine::CueStatus::Playing { elapsed, .. } if elapsed > 0.4)
        );
        release.send(Some(PathBuf::from("/recordings"))).unwrap();
        for a in poll_until_answered(&show, &mut st) {
            apply(a, &mut show, &mut e, &mut st);
        }
        assert!(matches!(
            &show.outputs[0].stream,
            Some(StreamOut { kind: StreamKind::Record { folder, .. }, .. }) if folder == "/recordings"
        ));
    }

    #[test]
    fn a_file_dialog_does_not_stop_the_show_while_it_is_open() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Wait, None, 0);
        if let CueKind::Wait(w) = &mut c.kind {
            w.duration = 5.0;
        }
        let wait = c.id;
        show.cues.push(c);
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        let (release, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::AddCue(CueType::Video), ask);
        assert!(st.dialog.is_some());
        // The dialog is open, and the show runs on behind it.
        e.fire(&show, wait);
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        for _ in 0..5 {
            e.tick(&show, 0.1);
            poll_dialog(&ctx, &show, &mut st, &mut actions);
        }
        assert!(actions.is_empty(), "nothing is chosen yet");
        assert!(
            matches!(e.status(wait), crate::engine::CueStatus::Playing { elapsed, .. } if elapsed > 0.4)
        );
        // A second request while one is open is ignored.
        let (_, ask2) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::OpenShow, ask2);
        assert_eq!(
            st.dialog.as_ref().unwrap().purpose,
            DialogFor::AddCue(CueType::Video)
        );
        // Closing the dialog on a file asks for what it was for.
        release
            .send(Some(PathBuf::from("/media/clip.mp4")))
            .unwrap();
        let actions = poll_until_answered(&show, &mut st);
        assert!(matches!(
            actions.as_slice(),
            [Action::AddCueFile(CueType::Video, p)] if p == Path::new("/media/clip.mp4")
        ));
    }

    #[test]
    fn cancelling_a_file_dialog_asks_for_nothing() {
        let show = Show::default();
        let mut st = UiState::default();
        let (release, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::ExportCueSheet, ask);
        release.send(None).unwrap();
        assert!(poll_until_answered(&show, &mut st).is_empty());
        // And another can be opened after it.
        let (_, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::OpenShow, ask);
        assert!(st.dialog.is_some());
    }

    #[test]
    fn what_a_dialog_asks_for_depends_on_what_it_was_for() {
        let p = || PathBuf::from("/x/y");
        let id = CueId(4);
        assert!(matches!(
            DialogFor::OpenShow.answer(p(), true),
            Action::OpenShowFile(_, true)
        ));
        assert!(matches!(
            DialogFor::SaveShow.answer(p(), false),
            Action::SaveShowTo(_)
        ));
        assert!(matches!(
            DialogFor::AddCue(CueType::Audio).answer(p(), false),
            Action::AddCueFile(CueType::Audio, _)
        ));
        assert!(matches!(
            DialogFor::BrowseFile(id, CueType::Video).answer(p(), false),
            Action::SetCueFile(CueId(4), _)
        ));
        assert!(matches!(
            DialogFor::LocateFile(id, CueType::Video).answer(p(), false),
            Action::RelinkCue(CueId(4), _)
        ));
        assert!(matches!(
            DialogFor::ExportCueSheet.answer(p(), false),
            Action::ExportCueSheet(_)
        ));
        assert!(matches!(
            DialogFor::RelinkFolder.answer(p(), false),
            Action::RelinkFolder(_)
        ));
        assert!(matches!(
            DialogFor::RecordFolder(OutputId(2)).answer(p(), false),
            Action::SetRecordFolder(OutputId(2), _)
        ));
        assert!(matches!(
            DialogFor::CollectMedia.answer(p(), false),
            Action::CollectMedia(_)
        ));
    }

    #[test]
    fn editing_the_show_while_the_open_dialog_is_up_is_noticed() {
        let mut show = Show::default();
        let mut st = UiState::default();
        let (release, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::OpenShow, ask);
        // The operator edits the show while the dialog is open.
        show.name = "Edited meanwhile".into();
        release
            .send(Some(PathBuf::from("/shows/other.newq")))
            .unwrap();
        let actions = poll_until_answered(&show, &mut st);
        assert!(matches!(
            actions.as_slice(),
            [Action::OpenShowFile(_, true)]
        ));
        // Untouched, it isn't.
        let (release, ask) = blocked_dialog();
        start_dialog_with(&mut st, &show, DialogFor::OpenShow, ask);
        release
            .send(Some(PathBuf::from("/shows/other.newq")))
            .unwrap();
        let actions = poll_until_answered(&show, &mut st);
        assert!(matches!(
            actions.as_slice(),
            [Action::OpenShowFile(_, false)]
        ));
    }

    #[test]
    fn choosing_another_file_for_a_cue_points_it_at_the_file_and_forgets_what_it_knew() {
        let mut show = Show::default();
        let id = video_cue(&mut show, PathBuf::from("/old/a.mp4"));
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        apply(
            Action::SetCueFile(id, PathBuf::from("/new/b.mp4")),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(file_of(&show, id), PathBuf::from("/new/b.mp4"));
        // A cue that has gone meanwhile is simply ignored.
        apply(
            Action::SetCueFile(CueId(999), PathBuf::from("/new/c.mp4")),
            &mut show,
            &mut e,
            &mut st,
        );
    }

    #[test]
    fn a_font_file_given_to_a_text_drops_a_family_it_hasnt() {
        let mut show = Show::default();
        let mut c = show.make_cue(CueType::Text, None, 0);
        if let CueKind::Text(t) = &mut c.kind {
            t.font.family = "DejaVu Serif".into();
        }
        let id = c.id;
        show.cues.push(c);
        let family = |show: &Show| match &show.cue(id).unwrap().kind {
            CueKind::Text(t) => t.font.family.clone(),
            _ => panic!(),
        };
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        // A file not read yet: the family (this computer's) is dropped, so
        // the cue draws in the file's own.
        let dir = crate::fonts::tests::test_dir("set_file");
        let hack = crate::fonts::tests::hack_file(&dir);
        apply(
            Action::SetCueFile(id, hack.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(show.cue(id).unwrap().kind.media().unwrap().file, hack);
        assert_eq!(family(&show), "");
        // One already read that has the family: it stays.
        let t0 = std::time::Instant::now();
        while !matches!(
            crate::fonts::look_at_file(&hack),
            crate::fonts::Looked::Read(_)
        ) {
            assert!(t0.elapsed().as_secs() < 10, "the file was never read");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if let CueKind::Text(t) = &mut show.cue_mut(id).unwrap().kind {
            t.font.family = "Hack".into();
            t.media.file = PathBuf::new();
        }
        apply(
            Action::SetCueFile(id, hack.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(family(&show), "Hack");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Poll the save in progress until it has finished.
    fn wait_for_save(engine: &mut Engine, st: &mut UiState) {
        let ctx = egui::Context::default();
        let t0 = std::time::Instant::now();
        while st.saving.is_some() || st.save_next.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the save never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            poll_save(&ctx, engine, st);
        }
    }

    fn save_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("newq_ui_save_{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn saving_is_written_in_the_background_and_then_the_show_is_clean() {
        let d = save_dir("ok");
        let path = d.join("a.newq");
        let mut show = Show {
            name: "Saved".into(),
            ..Show::default()
        };
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        frame_end(&show, &mut st, 0.0, false);
        // An old recovery copy is there, as after unsaved edits.
        std::fs::write(recovery::path_for(Some(&path)), "{}").unwrap();
        apply(Action::SaveShowTo(path.clone()), &mut show, &mut e, &mut st);
        assert!(
            st.saving.is_some(),
            "the request returns with the write still to do"
        );
        wait_for_save(&mut e, &mut st);
        assert!(st.saving.is_none());
        assert_eq!(Show::load(&path).unwrap().name, "Saved");
        assert_eq!(st.show_path.as_deref(), Some(path.as_path()));
        // The recovery copy is cleared (on a thread of its own, so a moment later).
        let t0 = std::time::Instant::now();
        while recovery::path_for(Some(&path)).exists() {
            assert!(
                t0.elapsed().as_secs() < 10,
                "the recovery copy was not cleared"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(st.saved_json, serde_json::to_string(&show).ok());
        // Save with a path already known saves there, without asking.
        show.name = "Saved again".into();
        apply(Action::Save, &mut show, &mut e, &mut st);
        wait_for_save(&mut e, &mut st);
        assert_eq!(Show::load(&path).unwrap().name, "Saved again");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_failed_save_is_logged_and_leaves_the_show_unsaved() {
        let d = save_dir("fail");
        let mut show = Show::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        let before = st.saved_json.clone();
        apply(
            Action::SaveShowTo(d.join("no/such/folder/a.newq")),
            &mut show,
            &mut e,
            &mut st,
        );
        wait_for_save(&mut e, &mut st);
        assert!(st.show_path.is_none(), "still untitled");
        assert_eq!(st.saved_json, before, "and still unsaved");
        assert!(
            e.messages.iter().any(|(_, m)| m.contains("Could not save")),
            "{:?}",
            e.messages
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A slow disk: each save waits on its thread until `release` is sent.
    fn slow_disk(st: &mut UiState) -> std::sync::mpsc::Sender<()> {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        st.save_hold = Some(std::sync::Arc::new(move || {
            let _ = wait.lock().map(|w| w.recv());
        }));
        release
    }

    #[test]
    fn a_save_as_asked_for_during_a_slow_save_is_still_written() {
        let d = save_dir("slow");
        let (first, second, third) = (d.join("a.newq"), d.join("b.newq"), d.join("c.newq"));
        let mut show = Show {
            name: "One".into(),
            ..Show::default()
        };
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        frame_end(&show, &mut st, 0.0, false);
        let release = slow_disk(&mut st);
        apply(
            Action::SaveShowTo(first.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(st.saving.is_some(), "the first is being written");
        // Two Save As while it is: the later one (and the show as it was
        // then) is what is written next; the status bar says so.
        show.name = "Two".into();
        apply(
            Action::SaveShowTo(second.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        show.name = "Three".into();
        apply(
            Action::SaveShowTo(third.clone()),
            &mut show,
            &mut e,
            &mut st,
        );
        assert!(
            e.messages.iter().any(|(_, m)| m.contains("Still saving")),
            "{:?}",
            e.messages
        );
        show.name = "Edited after".into();
        // The disk catches up.
        for _ in 0..2 {
            release.send(()).unwrap();
        }
        wait_for_save(&mut e, &mut st);
        assert_eq!(Show::load(&first).unwrap().name, "One");
        assert!(!second.exists(), "replaced by the later Save As");
        assert_eq!(Show::load(&third).unwrap().name, "Three");
        assert_eq!(st.show_path.as_deref(), Some(third.as_path()));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn long_show(n: usize) -> Show {
        let mut show = Show::default();
        for i in 0..n {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = format!("cue {i}");
            show.cues.push(c);
        }
        show
    }

    #[test]
    fn a_long_cue_list_draws_only_the_rows_in_view() {
        let ctx = egui::Context::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        let frame = |show: &Show, e: &mut Engine, st: &mut UiState, ctx: &egui::Context| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
                time: Some(1.0),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| cue_list(ui, show, e, st, &mut actions));
            out.textures_delta.clear();
            out.shapes.len()
        };
        let few = frame(&long_show(30), &mut e, &mut st, &ctx);
        let many = frame(&long_show(2000), &mut e, &mut st, &egui::Context::default());
        // Drawing every row of 2,000 would be tens of thousands of shapes.
        assert!(many < 1500, "{many} shapes for 2,000 cues");
        assert!(many < few * 3, "{many} shapes for 2,000 cues, {few} for 30");
    }

    #[test]
    fn the_about_window_opens_from_the_help_menu_and_draws_the_logo() {
        let mut show = Show::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        assert!(!st.show_about);
        apply(Action::ToggleAbout, &mut show, &mut e, &mut st);
        assert!(st.show_about);
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 500.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| about_window(ui.ctx(), &mut st));
        assert!(
            !out.textures_delta.set.is_empty(),
            "the logo was sent to the GPU"
        );
        out.textures_delta.clear();
        assert!(out.shapes.len() > 3 && st.show_about && st.about_logo.is_some());
        apply(Action::ToggleAbout, &mut show, &mut e, &mut st);
        assert!(!st.show_about);
    }

    #[test]
    fn the_test_mode_window_opens_from_the_help_menu_and_draws() {
        let mut show = Show::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        assert!(!st.test.open);
        apply(Action::ToggleTestMode, &mut show, &mut e, &mut st);
        assert!(st.test.open);
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            crate::testmode::gui::window(ui.ctx(), &e, &mut st)
        });
        out.textures_delta.clear();
        assert!(out.shapes.len() > 5 && st.test.open);
        // A show with unsaved changes can't be put aside for a test.
        st.dirty = true;
        assert!(st.test_refusal().is_some());
        apply(Action::ToggleTestMode, &mut show, &mut e, &mut st);
        assert!(!st.test.open);
    }

    #[test]
    fn the_sync_page_draws_and_the_test_cue_loops() {
        let mut show = Show::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        apply(
            Action::OpenSettings(SettingsPage::Sync),
            &mut show,
            &mut e,
            &mut st,
        );
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
            time: Some(1.0),
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            settings::settings_view(ui, &mut show, &mut e, &mut st, &mut actions)
        });
        out.textures_delta.clear();
        assert!(out.shapes.len() > 5, "the page has something in it");
        assert!(actions.is_empty() && st.settings_open());

        apply(
            Action::AddSyncCue(PathBuf::from("sync.mp4")),
            &mut show,
            &mut e,
            &mut st,
        );
        let cue = &show.cues[0];
        assert_eq!(cue.name, "Sync test");
        assert!(cue.kind.media().unwrap().loop_media);

        // Without ffmpeg there is nothing to make, and it says so.
        apply(Action::MakeSyncClip, &mut show, &mut e, &mut st);
        assert!(st.sync_note.contains("ffmpeg") && st.sync_clip.is_none());
    }

    #[test]
    fn scrolling_to_a_cue_far_down_a_long_list_brings_it_into_view() {
        let show = long_show(2000);
        let last = show.cues.last().unwrap().id;
        let ctx = egui::Context::default();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        st.selected = Some(last);
        st.scroll_to_selected = true;
        let mut t = 1.0;
        let mut run = |events: Vec<Event>, st: &mut UiState| {
            t += 1.0 / 60.0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 400.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| cue_list(ui, &show, &mut e, st, &mut actions));
            out.textures_delta.clear();
            actions
        };
        for _ in 0..4 {
            run(vec![], &mut st);
        }
        assert!(!st.scroll_to_selected, "the request was taken");
        // Click down the list: the last cue is on screen somewhere.
        let mut hit = false;
        for y in [150.0, 190.0, 230.0, 270.0, 310.0, 350.0, 385.0] {
            let at = pos2(300.0, y);
            run(vec![Event::PointerMoved(at)], &mut st);
            run(vec![button(at, true)], &mut st);
            let actions = run(vec![button(at, false)], &mut st);
            hit |= actions
                .iter()
                .any(|a| matches!(a, Action::Select(id) if *id == last));
        }
        assert!(
            hit,
            "the last of 2,000 cues was not on screen after scrolling to it"
        );
    }

    /// Drives the cue list with the mouse, applying the actions it asks for.
    struct ListMouse {
        ctx: egui::Context,
        e: Engine,
        t: f64,
        mods: egui::Modifiers,
        sent: egui::Modifiers,
    }

    impl ListMouse {
        fn new() -> Self {
            Self {
                ctx: egui::Context::default(),
                e: Engine::for_tests(),
                t: 1.0,
                mods: Default::default(),
                sent: Default::default(),
            }
        }

        fn frame(&mut self, show: &mut Show, st: &mut UiState, mut events: Vec<Event>) {
            self.t += 1.0 / 60.0;
            if self.mods != self.sent {
                events.insert(0, Event::ModifiersChanged(self.mods));
                self.sent = self.mods;
            }
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(self.t),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let e = &mut self.e;
            let mut out = self
                .ctx
                .run_ui(input, |ui| cue_list(ui, show, e, st, &mut actions));
            out.textures_delta.clear();
            for a in actions {
                apply(a, show, &mut self.e, st);
            }
        }

        fn row(&mut self, show: &mut Show, st: &mut UiState, name: &str) -> Rect {
            self.frame(show, st, vec![]);
            let rows: Vec<(CueId, Rect)> = self
                .ctx
                .data(|d| d.get_temp(egui::Id::new("cue_rows")))
                .expect("the list was drawn");
            let id = show.cues.iter().find(|c| c.name == name).unwrap().id;
            rows.iter().find(|r| r.0 == id).unwrap().1
        }

        fn click(&mut self, show: &mut Show, st: &mut UiState, name: &str, mods: egui::Modifiers) {
            let at = self.row(show, st, name).center() + vec2(40.0, 0.0);
            self.mods = mods;
            self.frame(show, st, vec![Event::PointerMoved(at)]);
            self.frame(show, st, vec![button(at, true)]);
            self.frame(show, st, vec![button(at, false)]);
            self.mods = Default::default();
        }

        /// Press on one row and let go on a place `frac` of the way down another.
        fn drag(&mut self, show: &mut Show, st: &mut UiState, from: &str, to: &str, frac: f32) {
            let a = self.row(show, st, from).center() + vec2(40.0, 0.0);
            let r = self.row(show, st, to);
            let b = pos2(a.x, r.top() + r.height() * frac);
            self.frame(show, st, vec![Event::PointerMoved(a)]);
            self.frame(show, st, vec![button(a, true)]);
            for i in 1..=8 {
                let p = a + (b - a) * (i as f32 / 8.0);
                self.frame(show, st, vec![Event::PointerMoved(p)]);
            }
            self.frame(show, st, vec![Event::PointerMoved(b), button(b, false)]);
            self.frame(show, st, vec![]);
        }
    }

    /// a, a group "G" with b and c in it, d, e.
    fn listed() -> Show {
        let mut show = Show::default();
        for n in ["a", "b", "c", "d", "e"] {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = n.into();
            show.cues.push(c);
        }
        let g = show.group_cue(1).unwrap();
        let gi = show.cue_index(g).unwrap();
        show.cues[gi].name = "G".into();
        assert!(show.move_into(3, g));
        show
    }

    fn names(show: &Show) -> String {
        show.cues
            .iter()
            .map(|c| match c.parent {
                Some(_) => format!("[{}]", c.name),
                None => c.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn ctrl() -> egui::Modifiers {
        egui::Modifiers::COMMAND
    }

    #[test]
    fn double_clicking_a_timeline_group_opens_it_in_the_editor_and_any_other_cue_fires() {
        let mut show = listed();
        let g = show.cues.iter().find(|c| c.name == "G").unwrap().id;
        let gi = show.cue_index(g).unwrap();
        if let CueKind::Group(gc) = &mut show.cues[gi].kind {
            gc.mode = GroupMode::Timeline;
        }
        if let CueKind::Wait(w) = &mut show.cues[0].kind {
            w.duration = 30.0;
        }
        let mut m = ListMouse::new();
        let mut st = UiState::default();
        let double = |m: &mut ListMouse, show: &mut Show, st: &mut UiState, name: &str| {
            m.t += 1.0;
            let at = m.row(show, st, name).center() + vec2(40.0, 0.0);
            m.frame(show, st, vec![Event::PointerMoved(at)]);
            for _ in 0..2 {
                m.frame(show, st, vec![button(at, true)]);
                m.frame(show, st, vec![button(at, false)]);
            }
        };
        double(&mut m, &mut show, &mut st, "G");
        assert!(st.timeline.open);
        assert_eq!(st.timeline.pinned, Some(TimelineKey::Group(g)));
        assert!(!m.e.is_active(), "it isn't fired");
        assert!(st.layout.is_open(Pane::Timeline));
        double(&mut m, &mut show, &mut st, "a");
        let a = show.cues.iter().find(|c| c.name == "a").unwrap().id;
        assert!(
            !matches!(m.e.status(a), CueStatus::Idle),
            "a plain cue fires"
        );
    }

    #[test]
    fn ctrl_click_adds_and_removes_cues_and_shift_click_takes_a_run() {
        let mut show = listed();
        assert_eq!(names(&show), "a G [b] [c] d e");
        let mut m = ListMouse::new();
        let mut st = UiState::default();
        let id = |show: &Show, n: &str| show.cues.iter().find(|c| c.name == n).unwrap().id;
        m.click(&mut show, &mut st, "a", Default::default());
        assert_eq!(st.selection(&show), vec![id(&show, "a")]);
        m.click(&mut show, &mut st, "d", ctrl());
        assert_eq!(st.selection(&show), vec![id(&show, "a"), id(&show, "d")]);
        m.click(&mut show, &mut st, "c", ctrl());
        assert_eq!(
            st.selection(&show),
            vec![id(&show, "a"), id(&show, "c"), id(&show, "d")],
            "in the order of the list"
        );
        assert_eq!(st.selected, Some(id(&show, "c")), "the last one clicked");
        // Ctrl-click again takes it out.
        m.click(&mut show, &mut st, "a", ctrl());
        assert_eq!(st.selection(&show), vec![id(&show, "c"), id(&show, "d")]);
        // A plain click goes back to one.
        m.click(&mut show, &mut st, "e", Default::default());
        assert_eq!(st.selection(&show), vec![id(&show, "e")]);
        // Shift-click takes everything between, in the rows as they are shown.
        m.click(&mut show, &mut st, "a", Default::default());
        m.click(&mut show, &mut st, "c", egui::Modifiers::SHIFT);
        let want: Vec<CueId> = ["a", "G", "b", "c"].iter().map(|n| id(&show, n)).collect();
        assert_eq!(st.selection(&show), want);
        // Choosing a cue some other way ends it too.
        st.selected = Some(id(&show, "e"));
        assert_eq!(st.selection(&show), vec![id(&show, "e")]);
    }

    #[test]
    fn a_change_in_the_inspector_is_made_in_every_selected_cue() {
        let mut show = Show::default();
        let mut ids = Vec::new();
        for _ in 0..3 {
            let mut c = show.make_cue(CueType::Wait, None, show.cues.len());
            c.name = format!("wait {}", ids.len());
            ids.push(c.id);
            show.cues.push(c);
        }
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        st.select_many(ids.clone(), ids[2]);
        let before = show.cue(ids[2]).unwrap().clone();
        // What the inspector does to the cue it shows.
        let i = show.cue_index(ids[2]).unwrap();
        if let CueKind::Wait(w) = &mut show.cues[i].kind {
            w.duration = 9.0;
        }
        show.cues[i].pre_wait = 1.5;
        let picked = st.selection(&show);
        spread_edit(&mut show, &before, &picked);
        for id in &ids {
            let c = show.cue(*id).unwrap();
            assert!(matches!(&c.kind, CueKind::Wait(w) if w.duration == 9.0));
            assert_eq!(c.pre_wait, 1.5);
        }
        let names: Vec<&str> = show.cues.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["wait 0", "wait 1", "wait 2"], "names stay");
        // The inspector draws with several cues picked, and with one.
        let ctx = egui::Context::default();
        for picked in [3, 1] {
            if picked == 1 {
                st.selected = Some(ids[0]);
            }
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 700.0))),
                time: Some(1.0),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut out = ctx.run_ui(input, |ui| {
                inspector(ui, &mut show, &mut e, &mut st, &mut actions)
            });
            out.textures_delta.clear();
            assert!(out.shapes.len() > 3);
        }
    }

    #[test]
    fn a_multiple_selection_does_not_come_back_with_another_show_or_a_playhead_that_returns() {
        let mut e = Engine::for_tests();
        let mut st = UiState::default();
        let mut show = listed();
        let id = |show: &Show, n: &str| show.cues.iter().find(|c| c.name == n).unwrap().id;
        st.select_many(
            vec![id(&show, "a"), id(&show, "d"), id(&show, "e")],
            id(&show, "a"),
        );
        assert_eq!(st.selection(&show).len(), 3);
        // Another show whose first cue has the same id as the one that was selected.
        let other = listed();
        assert_eq!(
            other.cues[0].id, show.cues[0].id,
            "ids start from the same number"
        );
        load_into(other, None, &mut show, &mut e, &mut st);
        assert_eq!(st.selection(&show).len(), 1, "one cue, not the old three");
        // The selection moves away and back to the same cue.
        st.select_many(
            vec![id(&show, "a"), id(&show, "d"), id(&show, "e")],
            id(&show, "a"),
        );
        st.selected = Some(id(&show, "e"));
        apply(Action::Move(0), &mut show, &mut e, &mut st);
        st.selected = Some(id(&show, "a"));
        assert_eq!(st.selection(&show).len(), 1, "the three are not back");
        // Undo does not keep one either.
        st.select_many(vec![id(&show, "a"), id(&show, "d")], id(&show, "a"));
        let json = serde_json::to_string(&show).unwrap();
        restore(&json, &mut show, &mut e, &mut st);
        assert_eq!(st.selection(&show).len(), 1);
    }

    #[test]
    fn the_cue_menu_acts_on_the_cue_clicked_and_keeps_a_selection_it_is_opened_in() {
        let show = listed();
        let id = |n: &str| show.cues.iter().find(|c| c.name == n).unwrap().id;
        let ctx = egui::Context::default();
        let menu = |c: &Cue, picked: &[CueId]| {
            let mut actions = Vec::new();
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 800.0))),
                time: Some(1.0),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                cue_context_menu(ui, c, &[], &[], false, picked, &mut actions)
            });
            out.textures_delta.clear();
            actions
        };
        let d = show.cue(id("d")).unwrap();
        // Opened on a cue of the selection: nothing reselects.
        let kept = menu(d, &[id("a"), id("d"), id("e")]);
        assert!(!kept.iter().any(|a| matches!(a, Action::Select(_))));
        // Opened on another cue: that one is selected.
        let moved = menu(d, &[id("a"), id("e")]);
        assert!(
            moved
                .iter()
                .any(|a| matches!(a, Action::Select(c) if *c == id("d")))
        );
        // Fire, Fade out and Stop name the cue clicked, not the one selected.
        let src = include_str!("ui.rs");
        for (label, aim) in [
            ("▶ Fire", "Action::FireCue(c.id)"),
            ("Fade out", "Action::FadeOutCue(c.id)"),
            ("⏹ Stop", "Action::StopCue(c.id)"),
        ] {
            let at = src
                .find(&format!("ui.button(\"{label}\").clicked()"))
                .unwrap();
            assert!(src[at..at + 120].contains(aim), "{label}");
        }
    }

    #[test]
    fn copying_cues_puts_some_text_on_the_system_clipboard_so_a_paste_arrives() {
        let ctx = egui::Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            events: vec![Event::Copy],
            ..Default::default()
        };
        let st = UiState::default();
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            keyboard(ui.ctx(), &Show::default(), &st, &mut actions)
        });
        out.textures_delta.clear();
        assert!(matches!(actions[..], [Action::Copy]));
        assert!(
            out.platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if !t.is_empty())),
            "nothing was put on the clipboard"
        );
    }

    #[test]
    fn right_clicking_selected_cues_keeps_them_selected_and_groups_them_together() {
        let mut m = ListMouse::new();
        let mut st = UiState::default();
        let mut show = listed();
        assert_eq!(names(&show), "a G [b] [c] d e");
        m.click(&mut show, &mut st, "a", Default::default());
        m.click(&mut show, &mut st, "d", ctrl());
        m.click(&mut show, &mut st, "e", ctrl());
        let at = m.row(&mut show, &mut st, "d").center() + vec2(40.0, 0.0);
        let right = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Default::default(),
        };
        m.frame(&mut show, &mut st, vec![Event::PointerMoved(at)]);
        m.frame(&mut show, &mut st, vec![right(true)]);
        m.frame(&mut show, &mut st, vec![right(false)]);
        for _ in 0..3 {
            m.frame(&mut show, &mut st, vec![]);
        }
        assert_eq!(
            st.selection(&show).len(),
            3,
            "the menu is open and nothing was reselected"
        );
        // A cue outside the selection is selected on its own by a right click.
        let at = m.row(&mut show, &mut st, "b").center() + vec2(40.0, 0.0);
        let right = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Default::default(),
        };
        m.frame(&mut show, &mut st, vec![Event::PointerMoved(at)]);
        m.frame(&mut show, &mut st, vec![right(true)]);
        m.frame(&mut show, &mut st, vec![right(false)]);
        for _ in 0..3 {
            m.frame(&mut show, &mut st, vec![]);
        }
        assert_eq!(st.selection(&show).len(), 1);

        // Group the three: one new group, in place of the first.
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        let mut show = listed();
        let id = |show: &Show, n: &str| show.cues.iter().find(|c| c.name == n).unwrap().id;
        st.select_many(
            vec![id(&show, "a"), id(&show, "d"), id(&show, "e")],
            id(&show, "d"),
        );
        apply(Action::GroupCue(id(&show, "d")), &mut show, &mut e, &mut st);
        assert_eq!(names(&show), "Group of a [a] [d] [e] G [b] [c]");
        assert_eq!(st.selection(&show).len(), 1, "the new group is selected");

        // Move them into the group that was there.
        let mut show = listed();
        let g = id(&show, "G");
        st.select_many(vec![id(&show, "a"), id(&show, "e")], id(&show, "e"));
        apply(
            Action::MoveIntoGroup(id(&show, "e"), g),
            &mut show,
            &mut e,
            &mut st,
        );
        assert_eq!(names(&show), "G [b] [c] [a] [e] d");
        assert_eq!(st.selection(&show).len(), 2, "still selected");
    }

    #[test]
    fn delete_duplicate_arm_and_move_work_on_everything_selected() {
        let mut show = listed();
        let mut m = ListMouse::new();
        let (mut e, mut st) = (Engine::for_tests(), UiState::default());
        m.click(&mut show, &mut st, "a", Default::default());
        m.click(&mut show, &mut st, "d", ctrl());
        apply(Action::ToggleArmed, &mut show, &mut e, &mut st);
        let armed = |show: &Show, n: &str| show.cues.iter().find(|c| c.name == n).unwrap().armed;
        assert!(!armed(&show, "a") && !armed(&show, "d") && armed(&show, "e"));
        apply(Action::ToggleArmed, &mut show, &mut e, &mut st);
        assert!(armed(&show, "a") && armed(&show, "d"));
        // Moving down takes both a step.
        apply(Action::Move(1), &mut show, &mut e, &mut st);
        assert_eq!(names(&show), "G [b] [c] a e d");
        assert_eq!(st.selection(&show).len(), 2, "still both selected");
        // At the end of the list the last can't move, and neither does the rest.
        apply(Action::Move(1), &mut show, &mut e, &mut st);
        // At the end of the list the last can't move, and so nothing else does.
        assert_eq!(names(&show), "G [b] [c] a e d");
        // Duplicate: a copy of each, and the copies are what is selected.
        apply(Action::Duplicate, &mut show, &mut e, &mut st);
        assert_eq!(show.cues.len(), 8);
        assert_eq!(st.selection(&show).len(), 2);
        // Delete takes them all.
        apply(Action::Delete, &mut show, &mut e, &mut st);
        assert_eq!(names(&show), "G [b] [c] a e d");
        assert_eq!(st.selection(&show).len(), 1, "one cue is left selected");
        // A group and its child together: deleted once, nothing else lost.
        m.click(&mut show, &mut st, "G", Default::default());
        m.click(&mut show, &mut st, "b", ctrl());
        apply(Action::Delete, &mut show, &mut e, &mut st);
        assert_eq!(names(&show), "a e d");
    }

    #[test]
    fn dragging_a_cue_reorders_the_list_or_drops_it_into_a_group() {
        let mut m = ListMouse::new();
        let mut st = UiState::default();
        // Onto the top half of a row: before it.
        let mut show = listed();
        m.drag(&mut show, &mut st, "e", "a", 0.2);
        assert_eq!(names(&show), "e a G [b] [c] d");
        // Onto the lower half of the last row: after it.
        m.drag(&mut show, &mut st, "e", "d", 0.8);
        assert_eq!(names(&show), "a G [b] [c] d e");
        // Onto the middle of a group: into it, at the end; the group opens.
        let mut show = listed();
        m.drag(&mut show, &mut st, "d", "G", 0.5);
        assert_eq!(names(&show), "a G [b] [c] [d] e");
        // Dropped by a child, a cue joins the group there.
        let mut show = listed();
        m.drag(&mut show, &mut st, "a", "c", 0.2);
        assert_eq!(names(&show), "G [b] [a] [c] d e");
        // And dragged out of a group to a top-level row, it leaves.
        let mut show = listed();
        m.drag(&mut show, &mut st, "b", "e", 0.8);
        assert_eq!(names(&show), "a G [c] d e b");
        // Dragging a cue of a selection takes the whole selection.
        let mut show = listed();
        m.click(&mut show, &mut st, "a", Default::default());
        m.click(&mut show, &mut st, "d", ctrl());
        m.drag(&mut show, &mut st, "a", "G", 0.5);
        assert_eq!(names(&show), "G [b] [c] [a] [d] e");
        assert_eq!(st.selection(&show).len(), 2, "they stay selected");
        // A cue not in the selection goes alone, and becomes the selection.
        let mut show = listed();
        m.click(&mut show, &mut st, "a", Default::default());
        m.click(&mut show, &mut st, "d", ctrl());
        m.drag(&mut show, &mut st, "e", "a", 0.2);
        assert_eq!(names(&show), "e a G [b] [c] d");
        assert_eq!(st.selection(&show).len(), 1);
        // A group isn't put into a group; dropping it on one goes beside it.
        let mut show = listed();
        m.drag(&mut show, &mut st, "G", "e", 0.8);
        assert_eq!(names(&show), "a d e G [b] [c]");
        // Show mode can't be dragged.
        let mut show = listed();
        st.show_mode = true;
        m.drag(&mut show, &mut st, "e", "a", 0.2);
        assert_eq!(names(&show), "a G [b] [c] d e");
        st.show_mode = false;
        // And a search, which hides most of the list, can't either.
        st.cue_filter = "wait".into();
        m.drag(&mut show, &mut st, "e", "a", 0.2);
        assert_eq!(names(&show), "a G [b] [c] d e");
    }

    #[test]
    fn the_show_is_serialised_when_something_may_have_changed_it_not_every_frame() {
        // Never, or told it changed, or doing something that edits: yes.
        assert!(json_due(false, false, false, 0.0), "the first time");
        assert!(json_due(true, true, false, 0.0), "told so");
        assert!(json_due(true, false, true, 0.0), "editing input");
        // Idle, or just the mouse about, a moment after the last time: no.
        assert!(!json_due(true, false, false, 0.016));
        assert!(!json_due(true, false, false, JSON_EVERY - 0.01));
        // But never unlooked at for long, whatever else is going on.
        assert!(json_due(true, false, false, JSON_EVERY));
    }

    #[test]
    fn only_input_that_can_edit_counts_as_editing() {
        let ctx = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(1.0),
                events,
                ..Default::default()
            };
            let mut seen = false;
            let mut out = ctx.run_ui(input, |ui| seen = ui.ctx().input(editing_input));
            out.textures_delta.clear();
            seen
        };
        assert!(!frame(vec![]), "nothing");
        assert!(
            !frame(vec![Event::PointerMoved(pos2(10.0, 10.0))]),
            "just moving"
        );
        assert!(frame(vec![Event::Text("a".into())]), "typing");
        assert!(frame(vec![press(Key::A)]), "a key");
        assert!(frame(vec![button(pos2(10.0, 10.0), true)]), "a click");
        // Still held on the next frame: a drag in progress.
        assert!(frame(vec![]), "the button is still down");
    }

    #[test]
    fn missing_files_are_found_on_a_thread_and_the_list_marks_them() {
        let d = media_dir("missing_check");
        let mut show = Show::default();
        let here = video_cue(&mut show, d.join("new/a.mp4"));
        let gone = video_cue(&mut show, d.join("new/gone.mp4"));
        let ctx = egui::Context::default();
        let mut st = UiState::default();
        // The first look starts a check and returns at once; nothing is marked yet.
        refresh_missing(&ctx, &show, &mut st);
        assert!(st.missing_check.is_some());
        let t0 = std::time::Instant::now();
        while st.missing_check.is_some() {
            assert!(t0.elapsed().as_secs() < 10, "the check never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
            refresh_missing(&ctx, &show, &mut st);
        }
        let _ = here;
        assert_eq!(st.missing, HashSet::from([file_of(&show, gone)]));
        // It isn't repeated until its time (egui's clock stood still here).
        refresh_missing(&ctx, &show, &mut st);
        assert!(st.missing_check.is_none(), "not due again yet");
        let _ = std::fs::remove_dir_all(&d);
    }
}
