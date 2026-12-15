# Previews and the control UI

Covers `src/app.rs`, `src/ui.rs`, `src/ui/` (menus, keys, settings, modern, preview), `src/dock.rs`, `src/preview_pace.rs`, `src/multiview.rs`, `src/history.rs`, `src/export.rs`.

Moved word for word from the Layout section of `CLAUDE.md` (commit 2589061). Read this before
working in these files, and keep it true when the code changes. A heading that says "Part of"
is a piece of a longer entry that covered several areas.

See also: the `src/ui/preview.rs` piece ends with `audio::LoadMeter` and `audio::cause` (the sound
mixer's load, `media-and-streams.md`'s area).

## Part of the `src/gpu.rs` entry: `src/ui/preview.rs`

  `src/ui/preview.rs`: every preview keeps the display's shape (`fit_picture`, `space`, `space_size`,
  `part_shape`, `outline`, `WholeViewport`: egui clamps a paint callback's viewport to the window, which
  squeezed the picture); `PreviewOutput::canvas` is the preview's shape, `picture` the canvas its layers are
  laid out on (the source picture for a `part_of`). `audio::LoadMeter` averages NewQ's mixing over
  `STEADY_BUFFERS` buffers, each capped at 1; `audio::cause`/`stream_errors_late()` tell the system calling
  late from slow mixing (`analysis::dropout_cause`).

- `src/app.rs`: windows and wiring. `src/ui.rs`: the control UI.
  Menus: `src/ui/menus.rs` draws the menu bar, the same in both interfaces (File, Edit, Cue with
  its `Add ▸` submenu, Window, Tools, Settings, Help); the menus' names are `settings::*_MENU` and
  every item a hint names is a `settings::MenuItem` (`TEST_MODE_ITEM`, `MEDIA_MANAGER_ITEM`,
  `STATISTICS_ITEM`, `TIMELINE_ITEM`, `TIMELINE_OPENS_ITEM`, `CART_ITEM`, `KEYS_ITEM`; `path()`
  makes the pointer), so a pointer follows a move. Each item goes through `menus::noted`
  (cfg(test): "Menu ▸ Item" and its rect in `menu_items`); `menus_tests.rs` clicks every item the
  0.26 menus had at its new place (`moved()`, both interfaces; `in_new_interface` says which classic
  Window items the new interface has not). The Window menu's middle is per interface:
  `classic_panes` (the pane ticks, Pop out/Dock back, New preview, Reset layout) or
  `new_interface_windows` (the views as `Action::ShowView`, the Timeline tick, which also goes to
  Editor, the Cart, which goes to Operator, `NEW_PREVIEW_WINDOW`, and the popped-out panes as ticks
  that close them); `every_window_item_in_the_new_interface_changes_what_is_drawn` clicks each
  through the whole window from four starting states.
  `src/ui/keys.rs`: `KEYS`, the keyboard table, which must equal README's Keyboard table (a test
  reads it, and checks every shortcut a menu prints is in it), and its window
  (`UiState::show_keys`, `Action::ToggleKeys`, Help ▸ Keyboard shortcuts). `Action::OpenLogFolder`
  (Help). The Displays page's *+ Add* scrolls to the new display (`UiState::reveal_display`).

## Leaving the show, saving, and dialogs (the main thread runs the show)

  **Nothing on the main thread waits for a person**: `App::pass` ticks the engine there (video
  frames, fades, pre-waits, network heartbeats). `src/ui/leave.rs`: the questions before the show is
  left, drawn in the window as an `egui::Modal` (both interfaces, and in each pop-out, whose
  `keyboard` also takes Ctrl+Q): `leave::ask(Leave::{Quit, New, Open, OpenFile(path)})` is called by
  `Action::Quit/New/Open`, `OpenShowFile(_, true)` (edited while the dialog was open; a handed-over
  show), a dropped `.newq`, and `UiState::quit_requested` (the main window's close button/Alt+F4, a
  Mac's app-menu Quit), taken at the start of `draw`. `UiState::question`: `Playing` (a quit while
  `engine.is_active()` or Show mode), `Unsaved(then)` (Save / Don't save / Cancel), `Saving(then)`
  (waits for `saving`, `save_next` and an open `dialog`, then goes on if the show equals
  `saved_json`, else asks `Unsaved` again: a failed or cancelled save never leaves), `Recover(path)`
  (the crashed session's copy, put up by `App::render_control` from `pending_recovery`; it is
  the autosave's own file, so the autosave is skipped while it is pending or offered,
  `UiState::offering_recovery`, which `after_panic` and `begin_test` keep; no test starts while a
  question is up, `test_refusal_base`). A clean quit isn't held by a file dialog open for something
  else. Buttons
  only set `UiState::answer` (never focusable, so Space/Enter stay GO; Esc, consumed by
  `leave::window` before `keyboard`, is Cancel; `leave::keys_behind` drops the editing, saving and
  opening keys while a question is up, the show's keys still work), acted on by `leave::settle` at the very end of
  `draw` (so a follower, whose actions are dropped, and a pop-out can answer). A quit that needs
  no asking or was agreed to sets `UiState::quit_now`, which `render_control` acts on (Test Mode's
  shutdown, `net_test_flush`, `stop_all`, exit). `test_locked`: Quit goes straight to `quit_now`.
  Deliberately leaving clears the recovery copy (`leave::go`). `quit_would_ask` feeds the Mac's
  `macwin::set_quit_freely`. Tests: `src/ui/leave_tests.rs` (whole window by mouse, engine ticked
  between frames), including `no_system_dialog_is_shown_on_the_thread_that_runs_the_show`, which
  reads `src/` and fails on any `rfd::`/`pick_file`/`pick_folder`/`save_file(` outside
  `DIALOGS_ALLOWED_IN` (the dialog threads: `start_dialog`, `start_slide_dialog`,
  `start_deck_dialog`, timeline `keys::pick_file`; builders `media_dialog`/`show_dialog`; and the
  exceptions where nothing plays: `open_main_window`'s failure, `crash::install_in`'s fatal box,
  `main.rs::hold_node_folder`).
  Saving: `start_save` writes on a `save` thread; one asked for while another is being written is
  kept in `UiState::save_next` (the latest, path and a copy of the show) and started by `poll_save`
  when that one ends, with "Still saving: …" in the status bar. A failed save is
  `tell_save_failed` -> `UiState::save_failed`, a non-modal "Save failed" window (`leave`) and a
  status-bar problem. File dialogs: `start_dialog` (`DialogFor`, a `file-dialog` thread, polled by
  `poll_dialog`), including `DialogFor::RecordFolder` for a recording's Browse….

## Part of the `src/app.rs` / `src/ui.rs` entry: selection and the clipboard

  Selection state: `multi` only counts while `selected == multi_for` (`sync_selection` at the start of `draw` and `apply`, and `forget_multi` in `load_into`, `restore` and the test stash), so an old selection never returns when ids repeat in another show. The clipboard remembers the show it came from (`show_epoch`) and whether it was cut: `paste_cues` remaps a fade/stop/control cue's target to the copy, clears targets from another show, and gives a cut its old ids back. The right-click menu's Fire/Fade out/Stop name the clicked cue (`FireCue` etc.), not `selected`. Copying also writes a short text to the system clipboard, since egui-winit sends Paste only when it holds some text. In a group, `crossfade_into_next` applies only to pictures on the same display and layer, and the automatic fade-out waits for the crossfade only while it is coming or running (`running` set in `tick`).

## Part of the `src/app.rs` / `src/ui.rs` entry: the cue list, preview panes, settings

  The cue list picks several cues (`UiState::multi`, only while `selected` is still `multi_for`, so any other way of choosing ends it; read it with `UiState::selection`): Ctrl/Cmd-click toggles, Shift-click takes a run of visible rows. Rows drag with egui's drag and drop (`DraggedCues` payload); the drop spot is worked out per row (top half before, lower half after, a group's middle into it) and `Show::move_cues` (`DropAt`) does the move, keeping groups whole and children in their groups. Delete, Duplicate, Move and arm act on the whole selection; so do `GroupCue` (`Show::group_cues`) and `MoveIntoGroup` (`move_cues` with `DropAt::Into`) from the cue menu, which keeps the selection when you right-click one of its cues (`cue_context_menu`'s `picked`). Tests drive the list with the mouse (`ListMouse`, rows recorded under `cfg(test)`); not looked at on a real screen beyond that.
  Preview panes (0.25.0): `dock::Pane::Preview(n)` carries an instance (0 the first; serde by hand: instance 0 is written `"Preview"` as before, others `{"Preview": n}`, n < `PANE_INSTANCES`; `Layout` is written as `LayoutFile`: `dock`/`popouts` as 0.24 reads them (other previews taken out, the first other one standing in for a closed first; 0.24 drops a file with an unknown or doubled pane and writes its default over it), the whole tree in `panes` and `more_popouts`; test `what_this_newq_writes_is_read_by_0_24_…` with a copy of 0.24's types), and `Layout::previews` (in `layout.json`, per computer) holds each one's `PreviewPane { mode: PreviewMode (Single/Multiview/Stage, lenient), output }`; `OPERATOR_PREVIEW` (255, the new interface's Operator view) and `WORKSPACE_PREVIEW` (254, slot only) are preview hosts that are no pane. `Layout::new_preview` (lowest free number, split right of the first docked preview) / `new_preview_window` (new interface, workspace), `Action::NewPreview` (Window ▸ New preview, or the new interface's New preview window; a header's `+` via `UiState::want_new_preview`); `UiState::note_preview_panes` (each main frame, before the dock is taken out) refreshes `preview_panes_open` and lets go of closed panes' settings (`forget_closed_previews`; a tab's × bypasses `Layout::close`), governor times (`PreviewGovernor::retain_hosts`), `preview_stage` and `multiview_editor`. `Prefs::multiview` (0.24) is moved into hosts 0 and Operator by `Layout::take_old_multiview` in `App::new`, once per layout (`Layout::took_multiview`, which 0.24 drops), and written on by `App::save_layout` (`Layout::old_multiview`: pane 0 in Multiview) so a downgrade keeps it. Slots: `gpu::Slot::single(host)`/`tile(host, n)` (host 0 keeps `Preview`/`Multi(n)`; others `Slot::View(host, place)`, made when first drawn per layer in `LayerTexture::extra` by `SlotMaker`, never shared; they go with the layer); ids `PreviewId::Single(host)`/`Tile(host, n)`/`Stage(host)` (and `Area(monitor)`, not a host's). Corners being edited: only `corner_host` (the first pane in sight, `UiState::preview_panes_seen`: popped out, or in front in a drawn dock; else Operator in the new interface) shows that output; the others keep their mode. Several Multiview panes share `Show::multiview`; the Layout window is drawn by the host that opened it (`multiview_editor: Option<u8>`). 3D mode calls `ui::stage_view::draw(ui, show, st, &mut StageViewState, PreviewId::Stage(host))` (the state taken out of `UiState::preview_stage` around the call; the caller doesn't ask the governor for it). Tests: dock.rs `several_previews_…`, `a_layout_with_one_preview_…`, ui.rs `two_previews_…`, `the_mode_switch_…`, `the_old_multiview_setting_…`, `both_interfaces_draw_two_previews_…`. `output_previews(ui, show, st, fill, host)` shows one output, chosen by its menu, or in Multiview every output in a grid (`multiview_grid`, `multiview_columns` by the width in sight; each tile is a cell of `preview::space_size` with the picture `fit_picture`d in it and drawn through `preview::callback` in its own `Slot::tile(host, n)`, since the tiles are painted in one frame at different sizes; at most `MULTI_SLOTS` tiles; only while no output's corners are being edited). That is `multiview_auto`, used while `Show::multiview` is None (unwritten; lenient, `multiview::lenient`); a layout (`src/multiview.rs`, pure: `Layout { shape, tiles: Vec<Option<OutputId>> }`, `Shape::Grid`/`Big` (1 large + N small), `CHOICES`, `set_shape`/`assign`/`swap`/`forget`, `arrange` places the tiles) is drawn by `multiview_layout`, slot = the tile's place, so one output may be in two tiles; an id not in `previews` is an empty tile and `Show::remove_output` forgets it. `tile_interact`: drag a tile onto another (`TileDrag`, egui dnd) swaps, right-click (or the name, a menu) assigns; on the automatic grid an edit first makes `Layout::from_auto`. *Layout…* opens `multiview_editor` (a `Window`, `UiState::multiview_editor`). Not editable in show mode (on a primary an edit resends the show), when `network::locked` or `test_locked`; Test Mode's `use_displays_as` clears it. Tests: `multiview.rs`, ui.rs `layout_frames`. The workspace's monitor stays one display. **Every preview gives way to the outputs, and every new kind of preview (a 3D view included) must go through the one governor**: `src/preview_pace.rs` (pure). `PreviewGovernor` (one per app, `UiState::preview_governor`): `UiState::preview_budget(PreviewId)` -> `PreviewBudget { draw, scale, every, paused }` each frame a preview would draw (due 2 ms early, `EARLY`, as `prepare_paced`; `PreviewId::Single(host)`/`Tile(host, n)`/`Stage(host)`/`Workspace`/`Other(name, n)`; each its own last time); a compositor preview turns it into `render::Pace::of` (None at full rate: the old straight draw). What counts is a **seen miss**: each output render thread compares what it presents with what it presented last (`render::Shot`: size, blend, each group's geometry, each layer's `LayerTexture::stamp`, opacity, fit, transform, colour, fx; a stamp is set from one global counter by every write, `mark_filled`, and `mark_drawn` for the 3D stage), and counts per slot frames with a new picture and, of those, the late ones (`FrameTimer::was_late`) in `NEW_PICTURES`/`SEEN_LATE` (`render::shown_totals`); a late frame repeating the last picture isn't counted (it can push the next new picture back a refresh: not counted either). `LATE`/`late_frames_permille` (every late frame, seen or not) stay for the status bar, Test Mode and reports; `late_frames_total`/`late_frames_drawing` are gone. `App::pace_previews` each pass: `PreviewGovernor::observe(now, Reading::of(forced, playing, shown deltas per window, crumbs::stall_count() delta, jolted), Prefs::preview_strictness)`, nothing counted while nothing plays; `jolted` = `Engine::jolts()` changed (cues started + seeks landed, counted where `apply_seek` clears `seeking`) or `picture_layers` made a new texture (`App::layers_made`; both kept until a pass that is `playing`; `seeking` is set by `Engine::seek` (net seeks and `net_correct`'s jumps too), `timeline_carry`, a timeline clip going round and `cards::take_up`; a re-anchor without a seek and a reader's own loop are no jolt): the next `GRACE` (1 s) of misses (and pictures) is dropped, for stepping down and for the surge alike (a stall still counts). Trouble = some window's seen misses in the last `WINDOW` (3 s, cleared at every level change) at least `MIN_SEEN` (2) and over `Strictness::share` (Relaxed 5 %, Strict 1 %; Off returns Full and resets, unless forced) of its new pictures (at least `LEAST_PICTURES`, 30), or a stall; it steps `Level` down (Full, Fps60, Fps30, Fps15, Fps5, Half (5, ½ size), Quarter (5, ¼), Paused) at most once a `WINDOW`, a stall or trouble right after a step up at most every `STEP_DOWN_EVERY` (1 s); up one after `PATIENCE` (2 s) without trouble, the wait doubling (to `PATIENCE_MOST` 20 s) when trouble follows a step up within `RELAPSE_WITHIN` (4 s: a stall at the next GO is no relapse), back after `FORGIVE_AFTER` (60 s) at Full. It learns when giving way doesn't help (a compositor hiccup, a lid, a basic display driver): trouble is counted (seen misses + stalls outside the grace); once a level has been stood at for `measure` (`MEASURE` 6 s, doubling to `MEASURE_MOST` 30 s) and is still in trouble (`troubled_at` within a `WINDOW`: stray misses under the line at a calm level are never judged; in practice Paused) with trouble there at least `HELPED_UNDER` (half) the way down's rate (`SLACK` 3), it jumps back to `ceiling` (Full) with a `Floor` (the rate since giving way): at or above the floor's level trouble steps down only on a `surge` (more than `SLACK` + `SURGE_FACTOR`x the rate over the time looked at: since the floor's `since`, at most `RECENT` 10 s, at least a `WINDOW`); a surge while `trying` (within `measure` of going up) is `TheirsAfterAll`: down, `measure` doubled, `ceiling` a level lower; a floor under Full tries the level above after `raise_wait` (`RAISE_FIRST` 20 s, doubling to `RAISE_MOST` 60 s). The rate is kept while the trouble goes on (`FLOOR_WINDOW`, never above what was `found`) and halves every `FLOOR_HALF_LIFE` (5 min) once it stops, forgotten under `FORGET_UNDER`. `Reading::forced` (`NEWQ_PREVIEW_PRESSURE`, a ‰ of new pictures late, against Relaxed's line when Off) is never learned and works under Off. `News` (`take_news`) and each step are logged by `App::pace_previews` with the worst window's seen misses and share; the notice says "Previews back: the displays' missed pictures aren't theirs" for `NOT_THEIRS_SAID`. Tests in `preview_pace.rs`: 25 fps on 100 Hz with a miss every 5/7 s stays Full, 60 on 60 with 10 % steps down, Strict vs Relaxed, Off, a stall, GOs (`jolted`), two-second recovery, relapse waits capped, own trouble learned and forgotten, previews that cause some of it settling at 30 with stray misses, a stall at every GO (one step each, back two seconds later), 60 a second drawn every time at 60 and 120 Hz; `engine::tests::a_later_seek_replaces_an_earlier_one` checks `jolts`. The user's limits (per computer, lenient, unwritten at their defaults; `Prefs::preview_limits()` -> `Limits { rate: Cap, size: SizeCap }`): `Cap` (Automatic, Fps60, Fps30, Fps15, Fps5) and `SizeCap` (Full/Half/Quarter, `effective_scale`; in `ask` it caps the budget's scale at every level, the 3D view's through `Quality::scaled_by`) are ceilings; `Prefs::previews_off` draws no preview at all (`ui::previews_off_line` in `output_previews` (not while lining up corners), `stage_view::draw` and the workspace's monitor: `OFF_WORDS` and *Turn previews on*; `pace_previews` returns Paused, so preview-only outputs upload once and the window draws at its least; the Displays page's area editor still draws); Settings ▸ Interface ▸ Previews (`settings::preview_settings`, a sentence per choice: `Cap::words`, `SizeCap::words`, `Strictness::words`; also `Prefs::fps_on_output`, which was a tick in each Preview pane's header); `notice` is the Preview pane's line. The main window's (and pop-outs') rate while playing is `window_fps` (never under `CONTROL_FPS_WHEN_PLAYING`). An output only previews show (no window, no stream) uploads its pictures only when `uploads_due` (the previews' rate; once while paused), else `held_layers` (`App::preview_uploads`, pruned to the show's outputs). Pacing such an output saves its uploads and the previews' drawing, not its decoding: its cues play on (FFmpeg decodes every frame). The Displays page's area editor is `PreviewId::Area(monitor)` (corner editing in a Preview pane stays ungoverned). Paced: `WholeViewport::prepare` -> `prepare_paced` composites into the slot's own texture (`PreviewCache` in the egui callback resources, size `Pace::size_for`, steps of 16 px) only when due or resized (`hold`: never, once it has one), and at once when the slot shows something else (`Pace::shows`, the output's id or `PreviewId::Area`'s monitor, and the shape: `Cached::shows`/`aspect`; a resize alone keeps a held picture), else notes `take_preview_due` (per window: `PreviewCache::window`) so the app draws that window once more then; `paint_paced` shows it (`SHOW_PICTURE_SHADER`). Outputs never read any of it (`render::pace_tests` compares an output's pixels). Tests: `preview_pace` (simulated pressure), `render::pace_tests`, ui.rs `every_preview_asks_the_governor_…`, the workspace test's `asked`. Not used: GPU queue time. Tried headless only (lavapipe). `PreviewGovernor` keeps a `Tally` of what it did since the app started (counted in its `observe`, never read by the decisions): seconds at each governed level (`secs_at`, before the computer's cap and previews-off, which come from `Prefs`), of them `secs_off` (Strictness Off) and `secs_forced` (`NEWQ_PREVIEW_PRESSURE`), `down`/`up` (a jump is one), each change as a `Step` (`at` in the tally's own seconds, from/to, the worst window `Governor::left` kept as the level was left, stalls, forced, the `News` with it) and each `News`, the last `Tally::KEPT` (4096) of each with running totals. Test Mode clones `tally()` at the start and takes `since(&start)` at the end (counts subtracted, times re-based to the stretch; `steps.len() < steps_total` means some were let go); `take_news` still hands each `News` out once, and `pace_previews` logs a step's window from `last_step()`. `src/ui/modern.rs`: the optional new interface (`Prefs::new_layout`, Window ▸ Interface or Settings ▸ Interface; `Action::SetNewLayout`): `draw` replaces the transport and dock when it is on, with `View`s Editor (cue list, inspector, active), Operator and Patch (painter-drawn signal flow; a drag from a cue port sets `MediaCue::output` or `audio_output`), reusing `cue_list`, `inspector`, `active_panel` and `output_previews`. The settings take the view's place while open. A view is chosen by `Action::ShowView` -> `modern::show_view` (the strip's tabs and the Window menu: closes the settings, opens or puts away the timeline workspace for the Timeline view). The cart: `cart_in_operator` (the layout's `Pane::Cart` open and not popped out, the same state the classic dock uses, so Window ▸ Cart is one tick in both) draws `ui::cart` as a bottom panel of the Operator view (`CART_HEIGHT`, two rows of buttons at 1280×760; asserted, with the GO and THEN list above it, by `the_cart_fires_and_stops_cues_from_the_operator_view_…`, which fires a cue by click and stops it from the right-click menu). The strip's toggle is "Show mode". Tests draw each view and drag routes; `PatchRects` and the `operator_go`/`operator_cart`/`cart_buttons` rects are test-only.
  `src/ui/settings.rs`: the settings page (a sidebar of `SettingsPage`s in
  groups, with badges; it replaces the cue list while open). **The groups above the line are saved
  in the show, THIS COMPUTER's pages (`SettingsGroup::Computer`, `in_show()` false) in `Prefs`/
  `node.json`**: Show (name and file, Stop All, Layers), Media (files, library), Show network, the
  PICTURE AND SOUND and REMOTE CONTROL pages; then Interface (Timeline editor first: with a Timeline
  pane open the classic window's settings are short; Classic or new; Previews with the fps tick) and
  This computer (Power with the battery badge, Decoding, Allowed here: streaming server and programs,
  Presenter remote while `clicker::AVAILABLE`, Logs and recovery). `SettingsGroup::caption` is drawn
  by `group_caption` under REMOTE CONTROL and THIS COMPUTER in the sidebar and the Settings menu.
  `SettingsPage` isn't serialised, so a page can move without a file changing
  (`settings_tests.rs`: each moved setting by mouse in both interfaces saves to its old field, a
  0.26 `prefs.json` and show are written back byte for byte). A setting goes on
  the page it belongs to (the show's, or this computer's); the displays, audio and sub display panels are
  functions in `ui.rs` that the pages call. **Pointers** ("Settings ▸ This computer ▸ Power") are
  never typed by hand: `settings::path(page, section)`, a `Section` (page, name, `this_computer`;
  `heading()` is what the page draws ("(this computer)" only on a show page), `path()` the pointer; `SECTIONS`, checked by ui.rs
  `every_pointer_names_a_section_that_is_on_its_page` through headings `section` (and a tab's
  label, `note_heading`) notes under cfg(test)), and `MenuItem` (`TEST_MODE_ITEM`, `MEDIA_MANAGER_ITEM`, `TIMELINE_ITEM`: the menu
  draws its `label`); re-exported from `ui` as `settings_path` etc. for `net/` and `testmode/`.
  Show network page: `settings::AUTOMATIC_TAKEOVER` (the show's `Show::takeover`, drawn by
  `ui/network.rs::takeover`; `network.md` has the rest); the status bar's takeover chip is
  `UiState::takeover_line`, on the computer that took control and on the old primary.
  Words: *display* (never "output" for one), *monitor* (the thing plugged in), *screen* (a 3D
  stage surface; display computers' cards keep "Screen N"), *audio output*, *3D stage*,
  *Test Mode*, *Media manager*, *Show mode*.

- The look (0.41): `src/ui/theme.rs` is the one theme: the type scale (`size::CAPTION`, `BODY`,
  `HEADING`, `TITLE`, `DISPLAY`), `space`, `radius`, `BUTTON_H`/`TRANSPORT_H`, the palette (greys
  `BG`/`INSET`/`ROW`/`RAISED`, text `TEXT_STRONG`/`TEXT`/`TEXT_WEAK`, one `ACCENT`, status `GO`,
  `PLAYING`, `STANDBY`, `WAITING`, `WARNING`, `ERROR`, `STOP`; `Level` for status messages),
  `one_line` (a one-row galley cut short with "…") and `apply`, which `setup_style` calls (the
  main window, each pop-out; most UI tests draw with egui's default style, so a token change
  doesn't move what they click). `ui.rs`'s `GO_GREEN`, `STOP_RED`, `PLAYING`, `PREWAIT`,
  `PLAYHEAD` are the theme's. Data drawings (room plan, timeline lanes, alignment) keep their own
  colours; `theme.rs`'s test checks the text's contrast.
  The cue list: `list_columns` (`COL_*`; Name and Target share what the others leave), each
  cell through `one_line` with the whole text on hover when cut; `row_progress` (`RowProgress`:
  a fill for elapsed or a pre-wait, `Open { glow }` pulsing over `PULSE_SECS` for a cue with no
  end, a pure function of egui's time). `src/ui/cue_media.rs` (`UiState::cue_media`): the
  column of thumbnails (96 × 54, FFmpeg a second in, through `net::media::local_path`) and mini
  waveforms (its own `wave`: FFmpeg killed at `LIMIT`, coarse peaks reduced by `slices` to
  `WAVE_PEAKS`; whether the file is there is looked at by the worker, a failure retried after
  `RETRY`; one FFmpeg couldn't read, or that ran past `LIMIT` or failed part way, is
  `Failed(None)` until `forget`), made on one `cue-pictures` thread (`Shared::alive`, cleared by
  a drop guard on every exit, with `crash::OnPanic` saying so, or by a failed spawn; `poll`
  restarts it when work waits, and drops results for files forgotten meanwhile) from a
  queue of the latest `QUEUE` asked for (rows in sight only; dropped ones are asked again), kept
  in an LRU of `KEEP`; each egui context keeps its textures (`KEEP_TEXTURES`, at most
  `UPLOADS_PER_FRAME`, keyed by each picture's number so a picture made again replaces the old),
  uploaded only when `PreviewId::Other("cue pictures", 0)` may draw (no repaint asked while it
  may not). `look` takes a `Budget` (`Draw`, `Later(every)`, `Paused`) and returns `Held` for
  rows the governor holds back: the list repaints after `every` (100 ms at `Draw`), never while
  paused, and a pause lets the queue go (`hold`); 250 ms only for jobs with the worker. No job
  starts unless that budget lets previews draw, nor with `Prefs::previews_off`,
  in Show mode (`CueMedia::hold` lets the queue go) or under `Prefs::hide_cue_media` (Settings ▸ Interface ▸ Cue list,
  `settings::CUE_LIST_LOOK`); off in tests unless `CueMedia::enabled`. `Action::SetCueFile`
  and the relink forget a file's.
  The status bar: `status_chips` -> (news, facts) of `StatusChip` (level, icon, short, full,
  `note` for the tests' `net_rects`); `adapters::status`/`basic_driver_status`,
  `network::status`, `net_media::status` return chips. `status_bar` draws a count chip (its
  click lists every message, `chip_list`) when there are several, then the news as they fit
  (`plan_chips`: the first, a `keep` one — the latest engine message, *Save failed* from `UiState::save_failed`
  — and a noted one always, each cut short so the ones after it keep at least their room; the count whenever anything
  isn't drawn), and the facts right-aligned in about half the bar (30 % with news, the show
  file cut short); facts left out are in the count's list, and a red network state is news (an
  error, counted), not a fact. Hover gives `full`. Engine messages carry no level, so they are
  Warning. A group child's indent is its number's only (the # column is 58 wide); the type icon is never
  indented or cut.
  The Active panel's bars: `paint_bar` draws `BarText` (left: where, right: what is left) on a
  line of its own over a `BAR_H` bar, so the playhead line never crosses the words;
  `progress_scrubber` uses it, its whole rect still the scrubber. The Preview header's rate is
  `fps_words` (short, detail on hover). The new interface's Editor has `editor_picture`: a
  foldable preview (`Prefs::editor_picture_folded`, per computer, written only when folded;
  Test Mode's `open_previews` names it) of host `dock::EDITOR_PREVIEW`
  (253) through `output_previews`, at most half the side panel's height. Tests: `theme.rs`,
  `cue_media.rs` (real media, Show mode, the LRU and the queue), ui.rs
  `the_editor_view_shows_the_picture_…`, `the_status_bar_is_chips_…`, `a_rows_progress_…`,
  `the_cue_lists_columns_…`, prefs `the_cue_pictures_column_…`. Looked at under Xvfb at
  1280×760 and 1920×1080, both interfaces.

- `src/dock.rs`: the pane layout (an `egui_dock` tree plus the popped-out panes),
  saved per computer as `layout.json` in the log folder, not in the show.
  `ui.rs::dock_area` draws the tiles; each pop-out is an OS window in
  `app.rs` (`PopoutWindow`) with its own egui context and render thread, drawn by
  `ui::draw_popout`. Opening a surface while other windows draw can fail to
  configure, so `Gpu::configure_checked` retries. A lost device drops the
  pop-outs and `reconcile_popouts` opens them again from the layout.

## Part of the `src/remote.rs` entry (a run of other files' notes): undo

  `src/history.rs`: undo (JSON snapshots of the show, bursts merged; `absorb` takes a change made for the show's own sake, a model screen's size brought up to date in `ui::draw`, as no step).

## Part of the `src/remote.rs` entry (a run of other files' notes): the cue sheet export

  `src/export.rs`: the cue sheet as CSV or a printable page (a timeline clip's Start, Track and Also
  on columns, its pre-wait left empty; marker rows, `Row::marker`, after the timeline's last clip).

## Canvases and mapped projectors' displays in the UI (mapping plan 4.3)

  `ui::display_label(show, id)` names a display in every list of displays: "Cyc (canvas)",
  "Projector 1 (shows the stage's screens)" (`MAPPED_LABEL`), "Surtitles (on Main)", else the
  name; `UiState::display_labels` holds them for the previews' menus (`tile_menu`,
  `preview_label`; made at the start of `draw` and `draw_popout`). The cue inspector's *Display*
  lists mapped projectors' displays last, greyed (`OutputChoices::mapped`,
  `MAPPED_TAKES_NO_CUES`), with a warning when the cue is on one. The Displays page: `StageRole`
  (Canvas, AlsoOnStage, Mapped, worked out each frame), the *Canvas*/*Mapped* tag,
  `stage_role_lines` ("Shown on:" and "Also on the stage:" with a button per screen,
  `Action::OpenScreen`; the count of cues a mapped display won't show; *Put it on a screen*,
  `Action::PutOnScreen`, for a display with no monitor on no screen), `no_monitor_words` (the
  monitor menu's first entry), the picture size for a canvas, and `mapped_shows_row` (in place of
  *Shows*; *Open Projector 1*, `Action::OpenProjector`; corners greyed). *+ Add ▸ Canvas*
  (`Action::AddCanvas`, `CANVAS_WORDS`). The Patch view (`ui/modern.rs`): a canvas's node says
  "canvas → Cyc", a mapped one's `MAPPED_LABEL`, and `Mid::takes_cues` keeps a cue from being
  dropped on it (`PatchRects::subs` for tests). Not changed (other owners' files): the Sync page's
  delay row of a mapped display (`ui/settings.rs`), `export.rs`'s display names.
  A mapped display's fine-tune (mapping round 2, agent C): `ui.rs::fine_tune_editor(ui, id, name,
  &mut Option<Mesh>, st, actions)` in place of its greyed corner pin (A's Projectors tab may call
  it too): *Fine-tune…* starts `Projector::fine` as a flat 3 × 3 grid and opens the display's
  geometry edit; `fine_tune_of(show, id)` points the preview's handles (`mesh_handles`),
  `Action::Nudge` and `mesh_editor(ui, id, &mut Mesh, st)` at it; `Action::EditGeometry` leaving
  a flat one sets it to None (nothing written). Notes "Displays ▸ <name> ▸ Fine-tune" and
  "… ▸ Reset". Tests: `ui/fine_tune_tests.rs` (both interfaces, by mouse; a display that isn't
  mapped keeps its own mesh).

- `ui/align_ui.rs`: camera alignment (`settings::ALIGN_CAMERA`, last section of the Displays
  page; its button `Action::OpenAlign`). The window (`window`, drawn by `ui::draw` beside the
  Media manager): camera (`Engine::cameras`, plus `SIMULATED_CAMERA` with
  `NEWQ_ALIGN_SIMULATE=1`), frame size, *Wait after a change* (latency ms), *Give up after* (s),
  this computer's displays (`candidates`: on a monitor here, not shared or mapped), *Look through
  the camera*; requests go to the app through `UiState::align.request` (`align::session`). The
  live camera picture asks the governor (`PreviewId::Other("align camera", 0)`) before uploading
  a new frame. *Brightness and colour: Match them too* (`Settings::light`, on by default). The
  result (in a vertical scroll area) adds `light_section`: the refusal in words, or *Match*
  (`AlignUi::light`), *Colour* (`light::Colour`, the matrix greyed unless `has_matrix`), the
  evenness and ΔE figures, `LightSolved::warning`, and *Show it as it would be after*
  (`AlignUi::show_after`: `after_gains` is one multiplier a cell, `factor^(1/g)`, and
  `texture_of`'s `level` multiplies only the pixels it keeps; no overlap tint; the texture is
  keyed by the choice only while it is ticked). The result: the still with each projector's outline, overlaps tinted from
  `Solved::cover`, the canvas with four draggable corners (`AlignUi::corners`, *Use these
  corners*, *Largest rectangle*), the words, unseen displays as warnings, *Apply*
  (`Action::ApplyAlignment` -> `session::apply`, an ordinary show edit so one history step) and
  *Cancel*. `refused` (Show mode, a follower, Test Mode) greys *Start* with its words and the
  app stops a capture when it becomes true; while cues play *Start* asks first (*Start anyway*,
  *Not now*: `AlignUi::confirming`). `closed`: closing the window cancels a capture or solve, and
  lets an unapplied result go (logged as that). A result applies only in the show it was captured
  in (`AlignUi::epoch`). Changing the frame size while looking reopens the camera. The *Edge
  blend* section says when a blend map is on (or one from a later NewQ is kept), with *Remove*;
  the black-level slider is greyed with a map (`black_level_usable`). Screenshots of the flow (simulated camera, Xvfb) were taken; the patterns
  on real monitors were not seen.
- `ui/mpcdi_ui.rs` (0.30): a display's *MPCDI* rows on the Displays page (not for a mapped
  projector's display or a sub display), before *Corner pin…*: *Use an MPCDI file…*
  (`DialogFor::MpcdiFile` -> `Action::UseMpcdi` -> `start_import`, the layout read on an
  "mpcdi-import" thread, `UiState::mpcdi.imports` with `show_epoch`; `take_imports` each frame
  drops another show's and gives `Action::SetMpcdi` with the first region no other display of that
  file uses, or `Action::MpcdiRefused`, said in red on the row from `MpcdiShared::refused`), *On*,
  *Region* (from `MpcdiShared::regions`, which the app fills from `MpcdiLive`), *Remove*, and the
  status in words (`mpcdi_live::Status::words`, red for a failure); `SET_ASIDE` under it while on.
  Controls are named by `mpcdi_ui::control` for the tests. Tests: `ui/projection_tests.rs`
  `an_mpcdi_file_is_chosen_…` (both interfaces, by mouse, a broken file's words),
  `an_mpcdi_file_read_for_a_closed_show_sets_nothing_in_the_next`.
- `ui/canvas_layout.rs` (0.29): a canvas's *Laid out* rows on the Displays page, drawn after
  `stage_role_lines` for `StageRole::Canvas` (details in `stage3d.md`, "Laid out from a seat").

## Live and generated pictures' pages (gaps plan)

  `ui/shader_cue.rs`: the shader cue's page (`inspector`: file, Browse… with a `.wgsl` filter in
  `media_dialog`, its state, a slider or colour per parameter, ↺), `fade_targets` (a fade cue whose
  target is a shader cue), `target_text`; `Looks` (`UiState::shader_looks`) reads and checks the
  file on a thread every `LOOK_EVERY`. `media_inspector` treats Shader as held, silent and with no
  file row; `OutputChoices::live_sound` shows a camera's Volume/Audio output when it plays its
  sound (`camera_sound_inspector`, `CAMERA_SOUND_WORDS`); the Deinterlace row
  (`DEINTERLACE_WORDS`) for video and camera cues. Cue ▸ Add ▸ On screen has Shader. Tests by
  mouse in both interfaces: `ui/shader_cue_tests.rs`.
- `src/ui/audio_buses.rs` (buses): the *Buses* section (`settings::BUSES`) at the end of
  `ui.rs::audio_panel` (drawn with no audio output too), each output's and bus's *Processing*
  (`processing_editor`), the crosspoint grid a bus and a cue's matrix share (`crosspoint_grid`,
  rows in sight only), a cue's *Bus* (`cue_bus_combo`), a fade cue's *Fades: A cue / A bus*, and
  `fade_curve_combo` (`ui.rs::curve_combo`, `Curve::FADES`). `Action::AddBus`/`RemoveBus` edit the
  show; `ResetBus` (*Put back*) is live. The Patch view (`modern.rs`) has a node per bus; a cue
  dropped on it sets `audio_bus`, on an audio output clears it. Controls are noted by name
  (`audio_buses::control`) for `audio_buses_tests.rs` (both interfaces, by mouse).

## Image sequences in the control window

  `src/ui/sequence_ui.rs`: *Cue ▸ Add ▸ Image sequence…* (`DialogFor::AddSequence`, one picture)
  and *Image sequence from a folder…* (`AddSequenceFolder`) -> `Action::AddSequenceFrom`; the
  dialog's thread reads the folder (`look_beside` into `UiState::seq_offer`, taken by the action
  with `take_offer`; without one the action reads nothing and says so). A picture picked by
  *Image…* that is a frame of a sequence asks (`SeqQuestion`, an `egui::Modal` drawn beside
  `leave::window`, before the keys: Esc cancels; buttons never take the keyboard):
  `Action::AddSequence` or `AddCueFileAsIs`; a picture with no numbered fellows is added at once
  as before. `add_sequence` adds a video cue as `add_cue` does and names it `shot_####.png`. The
  video cue's page: `sequence_ui::inspector` (the summary wrapped to the page, *Frame rate* with
  24/25/30/50/60, the folder read every 3 s on a thread by `Scans`: gaps, *Use them* when the
  folder's run differs), and *Play its N frames as a sequence* for a pattern an older NewQ left.
  *Locate…* and *Browse…* on a sequence's cue ask for a picture (`picks_a_frame`) and read its
  folder on the dialog's thread; `Action::SetCueFile` and `RelinkCue` take that (`apply_found`),
  else the frame's own name's pattern with the frames as they were: no folder is read on the main
  loop (`sequence::LISTED` counts listings per thread in tests). Missing media: a sequence is
  missing by its pattern (`m.file` in `UiState::missing`, from `refresh_missing`'s thread through
  `UiState::seq_listing`, which lists a folder again when its time changes or, short of frames,
  after `RELIST_INCOMPLETE`), looked for and suggested by its first frame (`relink::sought`);
  `relink::missing`/`is_there` on the main loop look at its first and last frames only;
  `wanted_files` adds the check's sequences to the searches; `relink::relink` turns first-frame
  keys into the pattern (`by_pattern`), so a picture cue of the same first frame is neither
  marked missing nor moved with it. `relink::apply` never shortens a sequence; `suggestions`
  and `search_within` never offer a file for itself. Media manager: one row per sequence
  (`sequence_row_words`, `UiState::seq_disk` by pattern). `relink::collect_sequences` copies each
  whole into `dest/<prefix>` (`_2`… when another's), its own folder known by `.newq-sequence`
  (the source pattern), never by frames of the same length; a frame is "already there" only with
  the same bytes. Convert to Hap and the waveform are not offered for a sequence. Tests:
  `ui/sequence_ui_tests.rs` (both interfaces by mouse; the question, Esc; the rate; an older
  NewQ's pattern; which dialog; nothing listed on the main loop), `relink.rs` (sequence tests),
  `bulk_edit.rs`.

- Object audio in the window: `ui/room_audio.rs`. `plan` (seen from above, x across, z down the
  page; points dragged in x/z, a click takes the first movable non-speaker there; the view frozen
  while dragging) used by `speakers_editor` (the table and plan, in each output's *Speakers in the
  room*), `place_editor` (a cue's *Place*, on a placed bus), `fade_place` (a fade cue's *Move its
  sound in the room*: a tick per part, written only where the user changes it), `bus_placement`
  (under each bus row; a placed bus with speakers hides its
  channels and matrix, `bus_rows`' `room`, and meters each speaker channel). The live sounds on
  the Audio outputs plan (`live_sounds`, `PreviewId::Other("room plan", n)`) and the cue page's
  "Now" dot (`live_place`, `Other("cue place", cue id)`) come through `governed`: asked anew only when
  the governor lets the plan draw (else the last answer), repainted at its pace while moving, at
  4 a second while standing, never while paused; neither asks when nothing is placed, nor a closed plan (`plan_open`). Tests
  `room_audio_tests.rs` (both interfaces, by mouse).
  *Picture precision* (`ui.rs::precision_row`, a display's card below its edge blend, not on a
  sub display): 8-bit / 16-bit as selectable labels, noted as "Displays ▸ {name} ▸ Picture
  precision ▸ {label}"; a newer NewQ's value is named beside them. Previews stay 8-bit whatever it
  says (the governor is unchanged). Test: `ui/projection_tests.rs` (both interfaces by mouse).
  *Dynamic range* (`ui.rs::range_row`, below it, not on a sub display): SDR / HDR (PQ) / HDR (HLG),
  greyed out below 16 bits with a hint; *SDR white* in nits while HDR; the window's note (sent,
  sent but unconfirmed, or why SDR is sent: monitor not in HDR, none offered, refused) from
  `UiState::output_hdr` (`compositor-and-displays.md`, "HDR output"). Previews stay SDR.

## The Audition window (`src/ui/audition.rs`)

  A floating `egui::Window` (no dock pane: the layout file is untouched), opened by an audition or
  *Window ▸ Audition* (`settings::AUDITION_ITEM`, both interfaces): the rows with Stop
  (`AuditionStop`/`AuditionStopWaiting`), Audition selected, Audition from here, Stop all, what
  would have been sent, why the sound is silent (`settings::AUDITION`, This computer, `Prefs::
  audition_output`/`audition_picture_off`, lenient, unwritten at default), and the picture. The
  picture is `UiState::audition_preview`, made by `App::audition_picture` from the audition engine's
  layers into `App::audition_textures` (uploads paced by `uploads_now` like preview-only work),
  drawn through `Slot::View(AUDITION_HOST = 253, 0)` and the governor (`PreviewId::Other("audition",
  0)`). `App::tick_audition` ticks it after Test Mode (dt 0 after a rest; stopped while
  `test_locked`); an audition keeps the control window drawing and the loop ticking, nothing else.
  Actions `AuditionCue`/`AuditionSelected`/`AuditionFromHere`/…/`ToggleAudition` go to
  `audition::apply` before anything else in `apply`: never edits (Show mode), let through on a
  follower, refused under Test Mode. The cue menu's Audition is `AuditionFromMenu`: the right
  click's `Select` (which moves the playhead) is preceded by `MenuOpened`, which keeps
  `UiState::menu_moved`, and the audition puts the selection and playhead back (cleared by any
  other action). A locked follower reads Alt+Space alone of the keys. Alt+Space is consumed before Space (egui's
  `matches_logically` lets Space match with Alt held); `output_key` takes it too. The cue menu's
  *🎧 Audition* (before the Show-mode cut) and the inspector's button. Tests:
  `ui/audition_tests.rs` (by mouse at 1280×760 in both interfaces and Show mode; Show mode with
  the house playing on a test card), `app/audition_picture_tests.rs` (lavapipe).

  After the review: the key is **Ctrl+Shift+A** (`AUDITION_KEYS`, Cmd+Shift+A on a Mac), before A
  (arm); Alt+Space and Shift+Space are what they were. The picture's host is
  `dock::AUDITION_PREVIEW` (252; `dock` tests the hosts that are no pane differ), its governor id
  `ui::audition::AUDITION_PICTURE`. Esc and STOP ALL (`Action::Panic`, `output_key`'s Esc) stop every
  audition too. The menu's Audition puts the playhead and selection back only if they are still
  what its right click made them (a GO meanwhile stays). `audition_note` is cleared by the next
  audition action.

## `src/ui/preview_edit.rs`: arranging pictures on the preview (0.44)

  WATCHOUT's stage / QLab's surface editor on a Single preview (`output_previews`, so the classic
  Preview pane, the new interface's Editor picture and Operator view; not Multiview tiles, the 3D
  view, a display whose corners are being lined up, nor a mesh-warped display). Pure maths, tested
  against `gpu::fit_rect` + `gpu::layer_placement` (every fit, crop, turn, mirror, non-square
  display): `Placed` (a picture on its display in display pixels, y down: scale and turn about the
  uncropped centre, as the compositor), `moved`/`scaled`/`cropped`/`rotated` and their `snapped_*`
  (`Targets`: display edges and middle, the other pictures up; reach `SNAP_REACH` points; sides
  snap only on an upright picture), `sane_crop` (the compositor's limits, `within`), `readout`,
  `ViewMap` (preview ↔ display through `PreviewOutput::warp`, so a corner pin or a part-of display
  works), `View` (zoom/pan per host, `UiState::preview_edit.views`, dropped by
  `note_preview_panes`, never saved; `most_zoom` keeps the drawn picture under 6000 px). Wiring:
  `gather` (in `draw`, before the panes: what is up where via `Engine::layers` + `active`, the
  selection's source sizes from the probe; text/shape use the home display's size), `overlay`
  (after the picture is drawn), `take_actions` (a click selects via `Action::Select`, in `draw`
  and `draw_popout`), `nudges`/`Action::NudgePicture` (arrows after a click in a preview,
  `focus`; `keyboard()` takes them before ↑/↓ select), F fits. Edits go straight into
  `MediaCue::transform` (the engine reads it each tick, so a playing cue follows). Undo: a press
  ends the burst before, `History::hold` keeps it open while held, `take_done` closes it after the
  release frame's JSON is seen (`acted || dragged` in `draw`). Off (no handles, no zoom) in Show
  mode; handles also off in a test and on a follower (`may_edit`). Pan: a middle drag or a drag on
  nothing, once past `CLICK_SLOP`, and only zoomed in (`View::kept`: no pan at or under fit).
  Space is always GO (the owner's ruling): nothing in the preview takes it. `focus` goes when its
  pane closes (`retain_hosts`), on a press no preview took in any window (`end_frame`, in `draw`
  and `draw_popout`), and on an `Action::Select` that wasn't a click on a picture (`selected`).
  Nothing here is judged by wall-clock age: a window at rest draws only on input, so `gather`
  skips only with no preview at all (classic: no Preview pane open; the new interface always has
  its Editor picture) or in Show mode. A drag ends when the show changes (`epoch`, checked in
  `gather` and in `overlay`, so a pop-out drawn first doesn't edit the new show) or when its
  preview has missed two main frames and hasn't been drawn for `GONE_AFTER` (150 ms: a discarded
  egui pass or a pop-out drawn less often doesn't end it). An action mid-drag: GO or a hotkey
  leaves the drag's step whole (`before_actions`); one that edits the show (Delete, Paste) ends
  the drag first, so it is a step of its own. `Seen` carries the fit the picture is drawn with
  (text and shape: Stretch) and `held` (its live transform isn't the stored one, `same_place`,
  NaN-safe: a fade, an outside value or keyframes; never for the pictures being dragged, whose
  live picture lags a tick; boxed as a ghost, and the readout says so for a drag begun on one). `View::rect` caps the zoom by `most_zoom` every frame (a grown pane). A drag
  crops each side at most `SIDE_CROP` (the inspector's 0.95); `sane_transform` guards writes. The governor: a zoomed picture is drawn through
  `preview::callback_sized` (its paced picture made at the fitted size, so zooming neither
  enlarges nor re-composites it out of turn), clipped to the bars. Tests: the module's own (maths)
  and `ui/preview_edit_tests.rs` (mouse, both interfaces: move by the pointer's travel as one undo
  step with a pause mid-drag, corner keeps aspect / Shift / Alt crops, snap and Ctrl, Show mode,
  ghost then up, click selects, wheel zoom, F, arrows, a playing picture follows live, Space-drag
  pans only over a zoomed preview, a popped-out preview's drag and arrows undo as steps).
## The inspector in tabs, cue templates, Paste properties (`src/ui/inspector.rs`, `show/props.rs`)

  The table of which tabs a kind has is `show::props::parts_of(CueType) -> &[Part]` (`Part`:
  Basics, Style (a text's only: `ui/text_cue.rs::style`, pasted as `PropGroup::Style`), Triggers,
  Time, Levels, Geometry, Effects); the tab bar, Paste properties' groups and the
  templates page all read it. A text's Basics is `text_cue::words` (source, toolbar, text box). `ui::inspector` (`use super::*`) holds the session state
  (`UiState::inspector: inspector::State`: the tab per kind, keyed by `CueType::label`, falling back
  to Basics; `focused` = the last click was in the inspector's area; the copied cue with its
  `show_epoch`; the dialog; the ticked groups; the templates page's kind) and draws `panel` (the
  "N cues selected" line, `header`: icon, number · name cut with "…", the kind as a caption, Fire /
  Audition / Fade out / Stop; `tab_bar`; then the tab in its own `ScrollArea`, bar always visible,
  `END_ROOM` under the last row). **The hosts don't wrap the inspector in a scroll area** any more
  (`pane_ui`'s Inspector, `modern::editor`), or the header would scroll away and the last row be cut.
  Ctrl+1…6 (`TAB_KEYS`, COMMAND) are consumed in `panel` only while `focused`. In `ui.rs`:
  `inspector` (spreads a multi-selection's edit, `spread_edit`, as before) → `inspector::panel` →
  `inspector_one(…, tab)`, which builds `FormCx` (everything the form picks from, owned, worked out
  from the show first, so the same form draws a template that isn't in `show.cues`; `template`
  hides Number, Name, File/Browse/Convert to Hap, the image sequence, targets, Hotkey, MIDI note,
  Timecode, Clock, a group's timeline settings) and calls `cue_form` (Basics: `identity_rows`
  beside `kind_form` from `SIDE_BY_SIDE` 720 px, else stacked; Triggers: `trigger_rows`; others:
  `kind_form`) and, outside the cue's borrow, `timeline::inspector_rows` (a control cue's on Basics,
  a clip's on Time) and the group's `timeline_panel` (Basics). `kind_form` gates each kind's part by
  tab (`fade_form` for fades); `media_inspector(…, tab)` gates its rows: Basics file + facts,
  Deinterlace; Geometry display, also on, layer, fit, opacity, `geometry_inspector`, Animate;
  Levels volume … channels, matrix; Time transition, fades, hold / in-out, waveform, loop, speed;
  Effects effects, Colour and key. A group's Basics: Mode, then Loop and Shuffle (a playlist that
  isn't a slide show) or *Don't repeat until all have played* (Random), and *Next* (`FormCx::
  group_next`, `Engine::group_next`) when it draws or loops; the cue list's group line is
  `group_target_text` (for a random or shuffled group "random · next 2.2", "shuffle, loop · next
  1.3": the column is narrow; else `cue_target_text`'s "enter · 3 cues", "in order, loop · 3 cues", `group_mode_words`). A slide show's Mode
  offers only the first two modes. Sections inside a tab are `inspector::section` headings, not
  collapsing headers. Test `every_control_drawn_before_the_tabs_is_in_some_tab` compares every
  text each fixture's tabs draw with `inspector/before_tabs.txt`, written from the one long form
  before the split (`NEWQ_WRITE_INSPECTOR_BASELINE`); a text changed on purpose goes in
  `said_otherwise`. Templates page: `templates_section`, at the end of Settings ▸ Show
  (`settings::TEMPLATES`). Paste dialog: `inspector::window` (drawn beside `keys::window`).
  Actions: `Action::Inspector(inspector::Do)`, applied by `inspector::apply`; every `Do` but
  CopyProperties and CancelPaste edits the show (refused in show mode by `apply`). Keys: egui-winit
  sends Ctrl+Alt+C/V as `Event::Copy`/`Paste` with Alt only in the modifiers, so `keyboard` turns
  them into Copy/Paste properties by `i.modifiers.alt`; a Paste arrives only while the system
  clipboard holds text, so the menus' *Copy properties* put some there. While the dialog is open (`State::is_pasting`), `keyboard` turns Esc into CancelPaste and gates every edit (copy, cut, paste, Delete, A, Ctrl+D, arrows; timeline `keys::handle` returns) while GO, Space, P, hotkeys and the presenter's keys run (Ctrl+Alt+X never touches the clipboard). `load_into`, `took_synced_show`, `set_show_mode(true)` and `begin_test` call `close_dialog`; the copy is kept across shows. It keeps its epoch, `props::timed` and whether it is a child, passed to `paste_properties_from` as `Source`; `end_test` re-stamps a copy made in the user's show (`TestStash::epoch`), and `took_synced_show` marks it `foreign` (no epoch bump). The dialog draws in the window that asked (`UiState::drawing_in`, set by `draw_popout`; the main window takes it if that pop-out is gone). A template hides a camera's and a sound input's device (they are each cue's own). Tests in
  `ui/inspector/tests.rs` (both interfaces drawn whole).

## Blend and mask in the inspector and on the preview (Dec 2026)

  `ui/mask_ui.rs`: `section` (heading `HEADING` "Blend and mask") at the end of the Effects tab
  for every kind with a picture (`media_inspector`, after Colour and key): Blend mode (a combo,
  each with `BlendMode::words`), Shape mask (tick; shape, middle, size, soft edge, invert),
  Mask picture (None / A picture file (asks `DialogFor::MaskFile` → `Action::SetMaskFile`, on a
  cue or a template) / Another cue (track matte), `FormCx::picture_cues`, never on a template),
  Masks by (light/alpha), Invert; `MATTE_WORDS`, `FILE_WORDS`. Media manager: `mask_file_row`
  (`relink::mask_files`, `DialogFor::LocateMask` → `Action::RelinkMask`), counted in
  `missing_count`, the missing check and the Media page. Preview (`preview_edit.rs`): `Seen::mask`
  (a selected picture's drawable shape); its outline dashed (`mask_outline`) with a round middle
  and a square corner handle (`mask_grips`), taken before the picture's own handles;
  `DragWhat::Mask` moves it by the pointer's travel or sizes it about its middle
  (`mask_dragged`, in the picture's frame through `Placed::back`), one undo step like a
  picture's drag (`dragging()` counts it). A preview with a blended or masked layer always draws
  through its paced picture (`OutputPreview::mixes`, `full_pace`), governed as before. Tests:
  `ui/mask_ui_tests.rs` (both interfaces, by mouse, scrolling the tab), `preview_edit.rs`'s
  `a_masks_handles_follow_its_picture_…`.

## Content variants in the window (`src/ui/variants_ui.rs`; Dec 2026)

  After the review: every switch by hand goes through `variants_ui::switch` (the engine's
  `choose`; alone the show takes it at once, on a primary when its command is done, from the
  app's `ShowEdit::Choose` via `taken`). **A switch is no undo step** (owner's ruling): `taken`
  writes `active` and `History::absorb`s the show; `restore` (Undo/Redo) keeps the choices in
  use (`keep_choices`) and absorbs. The top bar, the cue list's "· French" and the web state show
  the engine's choice (`Engine::choice_in`). Export's target column and the timeline's waveform
  read the choice in use's file.

  `cue_section` (the inspector's Basics tab, from `inspector_one` outside the cue's borrow, for
  a kind that `varies`): *Follows* (`NO_SET` or a set), then a row per choice (● the one in use;
  a file with *Change…*/*✕*, or *Its own: …* and *Choose…*, red when in `UiState::missing`; a
  text's words box with its own words as the hint) and `PLAYING_WORDS`; with no sets a pointer
  to `settings::VARIANTS` (Settings ▸ Show, before Cue templates). `settings_section`: per set a
  name box, the count of cues following it, *Remove set*, a radio per choice
  (`Action::ChooseVariant`), name boxes, *✕*, *+ Choice*; *+ Variant set*. `top_bar`: a combo per
  set at the right of the classic transport and the new interface's strip (greyed on a
  follower, `network::locked`, and under `test_locked`). `Action::ChooseVariant` is not in
  `edits_the_show` (it works in Show mode); `SetVariantFile`/`RelinkVariant` are.
  `DialogFor::VariantFile(cue, choice, type)`/`LocateVariant(path, type)` (the media filter
  of the type). A Set variant control cue's rows: `set_variant_rows` (FormCx::variant_sets);
  the cue list's target says `set_variant_words` (`timeline::describe_control`). Cue list:
  `name_and_variant` ("Welcome   · French"), the missing mark, target text and the network's
  `cue_mark` read `Engine::played` (the choice in use). Media manager: `variant_file_row`
  (through the shared `file_row`, as `mask_file_row` now is), counted in `missing_count`, the
  files the missing check looks at and the Media page's count. Tests:
  `ui/variants_ui_tests.rs` (by mouse in both interfaces; the top bar in Show mode; the cue
  list's mark; OSC, web and `run_remote`; relink/collect/manifest; templates, paste and
  spread).
## The waveform editor (Dec 2026)

  `src/ui/wave_edit.rs` replaces `waveform_trim` on the Time & loops tab (audio and video): modes
  `Mode::Trim` (in/out, as before), `Slices` (click adds, drag moves, right-click removes a marker;
  *Add at playhead*), `Envelope` (click adds a point on the line as it is, drag in time and dB,
  right-click removes); plays drawn over each slice, a row per slice (count or *Until devamped*; the
  last is the cue's Loop), *Clear slices*/*Clear envelope*; zoom (+/−/Fit, Ctrl+wheel), scroll slider,
  the white playhead (`Engine::file_place`). Mode and view in egui temp data per cue. Undo:
  `wave_edit::take_undo` read in `ui::draw` (a press ends the burst before; a drag holds it). A drag
  is taken at its press origin. Tests: `ui/wave_edit_tests.rs` (both interfaces, by mouse, one undo
  step each; `WaveformCache::put` gives the test a waveform).

## Played marks and flagged cues (Dec 2026)

  Cue list (`cue_list`, both interfaces share it): a cue with `Engine::has_played` has its number
  in `theme::TEXT_WEAK` and `played_tick` (painted, `PLAYED_TICK_W` taken from the number's room)
  at the end of the # column; `Cue::flagged` draws `flag_mark` (a painted pole and pennant in
  `theme::WARNING`, no font glyph) at the end of the Name column (`FLAG_W` taken from the name's
  room). No column was added. `cue_marks` (cfg(test)) notes (id, played, flagged) per drawn row.
  Find: `flagged_filter`; a *Flagged* button (noted `find_flagged`) beside Find while any cue is
  flagged fills the box with `show::FLAGGED_WORD` (Find takes it from 3 letters of its start: "fla", "flag"). Actions: `SetFlagged`, `ToggleFlagged` (the
  selection takes the first's opposite), `ClearFlags` (all three in `edits_the_show`: refused in
  Show mode, one undo step each since an action ends the burst), `NextFlagged` (`Show::next_flagged`
  in the active list, going round; moves the playhead (`select`); unfolds a folded group as its
  arrow's `ToggleGroup` does, saved and a step to undo; works in Show mode) and `ClearPlayed`
  (`Engine::clear_played`; works in Show mode, no undo step). Keys: Ctrl+Shift+F (taken before
  Ctrl+F, done only when not typing and no paste dialog), Ctrl+G. Menus: the right-click menu's
  *Flag*/*Unflag* (after the Show-mode cut; noted `menu_flag`), the Cue menu's `FLAG_ITEM`,
  `NEXT_FLAGGED_ITEM`, `CLEAR_FLAGS_ITEM`, `CLEAR_PLAYED_ITEM` (`settings::MenuItem`s). The
  inspector's Basics: *Flagged* beside *Armed* on its row (no row added; not on a template; noted `inspector_flagged`). OSC: QLab's
  `/cue/x/flagged` becomes `remote::Command::Flag` -> `run_remote` -> `SetFlagged`. Tests:
  `ui/flags_tests.rs` (whole window by mouse and keys, both interfaces, undo).
  `FLAG_ITEM` reads "Flag / Unflag" (the menu draws it as is); `CLEAR_PLAYED_ITEM` is greyed on a
  follower (`network::locked`), with a hover saying the primary clears them. Find's *Flagged* is a
  framed `Button::selected`, filled `theme::ACCENT_FILL` while on. Remote arm/flag: `ui::remote_edit`
  (`remote.md`). More tests in `flags_tests.rs`: an audition leaves no mark; Ctrl+Shift+F and
  Ctrl+G do nothing while typing in Find.

## Wipes in the inspector and the right-click menu (Dec 2026)

  The Time & loops tab's *Transition in* row and the cue list's right-click *Transition* radios
  list `Transition::ALL`, which has Wipe, Iris and Clock wipe after the dips. For a wipe,
  `ui.rs::wipe_rows` adds *Direction* (a combo of `WipeShape::directions`, shown through
  `direction_for`; a newer NewQ's way is written over only when another is picked) and *Soft
  edge* (`percent`, 0..50 %). The cue list's fade column shows `short_label` ("Wipe", "Iris",
  "Clock") with the time. No icons for the transitions yet.

## The Overrides (`src/ui/overrides.rs`; Dec 2026)

  `dock::Pane::Overrides` ("Overrides", companion the Preview; `settings::OVERRIDES_ITEM`).
  Layout file: it is a pane no NewQ before 0.52 knows (`newest_pane`; 0.25–0.51 give up on the
  file at an unknown pane in `panes`/`more_popouts`), so `LayoutFile` writes three tiers: `dock`/
  `popouts` (0.24), `panes`/`more_popouts` (0.25–0.51, no Overrides), `all_panes`/`newer_popouts`
  (everything, only when they differ); read newest first. Test `dock.rs`
  `the_overrides_pane_is_kept_from_where_an_older_newq_reads`. Classic: a pane (`pane_ui`, the
  Window menu's ticks from `Pane::ALL`). New interface: `modern::overrides_in_operator` (open and
  not popped out) draws it as a right panel of the Operator view; the Window menu's tick
  (`Action::ToggleOverrides`, which also goes to Operator) and Pop out / Into the Operator view.
  Key **Ctrl+Shift+O** (`keyboard`, before Ctrl+O). `panel`: SOUND (all, then each audio output)
  and PICTURE (all, then each display), a row each (`strip`: name cut by `one_line`, a slider
  filling the row, the value in `theme::WARNING` when away, Mute/Black filled `theme::STOP` when
  on, ↺); a double-click on the slider (read from the pointer too: a slider takes the press as a
  drag) resets; the faders keep to `FADER_MOST` (the Operator view's panel sizes itself to its
  contents). `Action::SetMaster`/`ResetMaster` are not in `edits_the_show` (Show mode, no
  undo step, the show untouched). Greyed on a follower (`network::locked`) and under
  `test_locked`; a locked follower lets `ToggleOverrides` (and its Ctrl+Shift+O) through, so a
  backup sees the primary's masters. The MIDI page's *Moves* combo (`settings::fader_masters`)
  clears a fader's cue number when a master is chosen. Controls noted by `overrides::control` through `audio_buses::note_control`.
  Status bar: `overrides::chip` is pushed first, `kept` and `noted("overrides_warning")`, so
  `plan_chips` always draws it; Error for a mute or black, else Warning; by the settings, not
  the glide. The picture: `app.rs` puts `master_cover` (the app's one black texture,
  `App::black_texture`, dropped by `forget_pictures`) at `1 - cover_level` right over each
  display's picture layers, before the frame-rate label and the test patterns (never dimmed: a
  line-up in a blackout) and before the 3D stage's pictures, streams, MPCDI content and previews
  take them; cards, line-up crosses and alignment are added later and stay bright.
  `cover_level(engine, id, source, composed)`: a display made of other displays' pictures (a
  mapped projector's, one showing the 3D stage) takes only its own `Display(id)` master (theirs
  are in their pictures); `update_streams` covers a mapped display's `MapUse::Stream` frame with
  it too. Test `a_mapped_display_takes_the_picture_master_once` (the map stood in for by a
  texture of the canvas's covered picture). Pixel-tested on the plain
  composite only (lavapipe); a mapped projector's and an MPCDI display's cover is by the code
  path (their frames are drawn into textures the list shows), not pixel-tested. `playing` includes
  `masters_moving`. Tests: `ui/overrides_tests.rs` (both interfaces by mouse at 1280×760:
  Ctrl+Shift+O, Black, ↺, a fader dragged, a double-click, Mute in Show mode, the show and
  undo untouched; a locked backup opens it by key and its clicks move nothing; the warning drawn at 420 px with four messages up; OSC by
  place and name through `run_remote`), `ui::keys` (README table).
