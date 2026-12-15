# The show and the engine

Covers `src/show.rs`, `src/engine.rs`, `src/speed.rs`, `src/fx.rs`, `src/live_text.rs`, `src/shape.rs`, `src/text.rs`, `src/fonts.rs`, `src/show/text_style.rs`.

Moved word for word from the Layout section of `CLAUDE.md` (commit 2589061). Read this before
working in these files, and keep it true when the code changes. A heading that says "Part of"
is a piece of a longer entry that covered several areas.

See also: `remote.md` holds the one line on `src/text.rs` (text cue rendering), in the `src/remote.rs` entry.

- `src/show.rs`: the show data model and `.newq` (de)serialisation, plus the
  group, arm, cue-list and audio-output structure helpers. Cue lists: `Cue::list`
  (0 = main) and `Show::lists`; the cues of a list are kept together in
  `Show::cues`, the main list first (`normalize_lists` repairs a loaded show), so
  `next_top`, `move_cue` and `insert_slot` stay inside a list. The engine's
  `playhead` is the active list's; the other lists' are in `list_playheads`.
- `src/show/compat.rs`: a show from a newer NewQ (R4 and R10 of the 2026-11-26 reviews). Nothing
  in a show stops it loading: a cue whose kind is unknown, or whose kind's settings can't be read
  (an unknown `ControlAction` or `TimelinePoint` included), is `CueKind::Unknown`
  (an untagged `Value`, the kind as written, `CueType::Unknown`); `Engine::fire` turns it away
  before the network gate and `start_with` before anything starts, so it is never played or sent;
  `bulk_edit` leaves its kind alone; `normalize_groups` keeps its children its own; the cue list
  and export show `CueKind::unknown_note`. `Transition`, `Fit`, `ContinueMode`, `EffectKind` and
  `CueColor` have an untagged `Other(Kept)`: `Kept` is an interned `&'static Value`, so they stay
  `Copy`/`Eq`/`Hash` and write the value back; they act as `FadeIn`, `Contain`,
  `DoNotContinue`, nothing (neither `is_video` nor `is_sound`) and grey. `GroupMode::Other(Kept)`
  (0.46; before, an unknown mode made the cue `Unknown`): the group stays a group with its
  children, and is never played (`Engine::cant_play` and `start_with` refuse it; `cue_duration`
  0; Test Mode's ceiling skips it); its children still fire on their own. `GroupCue::extra`
  (flattened, unwritten when empty) keeps such a mode's own fields; `CueKind::plays_here` (known and
  not a group of a later mode) is what the "can't play here" counts (`ui/newer_file.rs`,
  `net::play::read_show`), `start_with` and QLab's `isBroken` read. `Cue::extra` and
  `Show::extra` (`#[serde(flatten)]`) keep unknown fields; fields deeper in a known cue (a
  `MediaCue`'s, an output's) are still dropped. `compat::lenient`/`lenient_vec` read as the
  default the few kinds outside a cue that aren't kept (`wait_cards`, an output's `stream`, a
  cue's `timecode`/`clock`, a timeline's `tracks`). `Show::save` writes `saved_with` (this
  NewQ's version) into every file; in memory it is as read and written only when set, so the
  network hash, undo and the dirty check don't see it. `ui/newer_file.rs`: a file saved by a newer
  NewQ (`compat::newer_than_this`) gets a strip over the window and its path is kept from a plain
  Save (`save_target`) until the show is saved anywhere (`saved`); the recovery copy is beside the
  file, and the protection is in `UiState` (by path), so undo and a recovery restore keep it.
  `net::play::read_show` is the follower's parse (`take_show`, `play_load_kept`).
- `src/engine.rs`: GO, pre-waits, continues, transitions, fades, groups, preload.
  `Engine::fire` takes the cues one firing leads to (continues, a group's children, Start
  cues) from `fire_queue`, never nested; the outermost call counts what it starts
  (`FIRE_TIMES_PER_CUE` starts of one cue, `FIRE_TOTAL_MIN` or twice the show's cues in all,
  R1): past that it clears the queue and says which cue came round, so cues that take no time
  and lead back to each other can't spin the main thread. Every path that starts a cue from
  inside another (control actions, `fire_next`, groups, `go`, `deck_step`, hotkeys, remote and
  network commands) reaches the queue through `fire`, so the count sees it; a timeline's clips
  are started by its run (`timeline_step`, `MAX_STARTS`, `MAX_JUMPS`).

- Screens that move on a cue (mapping plan 4.2, round 3 agent A; tried only in simulation).
  `src/show/screen.rs`: `CueKind::Screen(ScreenCue { screen, to: ScreenTarget, duration, curve })`
  (`ScreenTarget`: six `Option<f32>` in `AXES` order x, y, z, yaw, pitch, roll; `apply` keeps a
  number not given or not finite; `whole`; all unwritten at defaults; `"Screen"` in
  `compat::KNOWN_KINDS`, so an older NewQ's `Unknown` keeps it), `Show::movable_screens` (any cue
  naming it, armed or not: never changes at a GO) and `Show::screen_places` (each cue's place, in
  show order, from home); `stage3d::Show::movable` scans the cues; `paste_cues` clears the screen
  of a cue from another show (or of one the show lacks). `src/engine/screens.rs`: `Screens` (by
  `SurfaceId`: six `Axis { param: Param, clock }`, an `Ease`), never in `Show::stage3d`. A screen
  cue plays as `ActiveKind::Fade` with its length (so a shared clock, `net_backdate`, a pause and a
  timeline's clock keep its time, `fade_from`) and `screen_cue` starts a `Param` ramp per number
  given from where the screen is shown; `screens_tick` (after `tick_inner`) puts each ramp at its
  clock's time by `Param::ramp_at` (absolute, not summed): the cue's `elapsed`/`anchor` while it
  plays, then on by that anchor (or `dt`) once it is gone, so *Stop all*/*Panic* leave it going to
  where it was told (`Clock::standing` when its cue's time stood that tick); a part-way start (`at.from`)
  bends the ramp's start so the screen doesn't jump; a timeline seek starts no screen clip; it drops screens no cue moves or the show lacks. `show_opened` puts all home.
  API: `screen_at`, `moved_screens` (for `StageLive::send`, `UiState::screens_now`),
  `screens_moving` (the main loop should keep ticking), `put_screen` (gated: `Command::PutScreen`),
  `screen_cue_length`. Tests: `engine/screens_tests.rs`, `show/screen.rs`'s tests,
  `ui/screen_cue_tests.rs`. UI: `ui/screen_cue.rs` (`Choices::of` before the cue is borrowed,
  `inspector`, `target_text`, `HONEST_WORDS`), `Action::PutScreen`, Cue ▸ Add ▸ "On the 3D stage".

## Part of the `src/app.rs` / `src/ui.rs` entry: group crossfade, shape cues, editing several cues

  Group crossfade: in a "play in order" group a child whose next sibling crossfades in (`crossfade_into_next`) is not faded out by itself, and `advance_groups` starts the next one that long before it ends; a held next cue (`holds`: picture, text, shape, camera) gets the overlap added to its hold (`Engine::started_early` -> `ActiveCue::extra_hold`, which the per-tick hold update adds back), so the group keeps its timing; a video can't, so `cue_duration` subtracts a crossfade into a video, and a next child with a pre-wait doesn't overlap. Shape cues: `show::ShapeCue` (`ShapeKind`), drawn by `shape::render` at the display's size on a thread (`Engine::prepare_shape`, which hands the picture over as `PreparedKind::Text`, like a text cue). Editing several cues: `inspector` wraps `inspector_one` and `spread_edit` makes in the other picked cues what changed (`bulk_edit::spread` compares the cue as JSON before and after, skipping the fields that are a cue's own, `target` and `device` included). A list missing from the file is empty, so a list that appears or empties is a length change and isn't spread; an item with a `kind` (an effect) is addressed as `<index>#<kind>` and changes only the same kind; `start`/`end` reach only the same cue type (`SAME_KIND_ONLY`); `inspector` spreads only on a frame with user input. `Engine::tick` copies the show's layer, geometry, colour, effects, fit, output and hold time into the cues playing (the block under `if let Some(m) = media`), and a shape or typed text is drawn again when `drawing_key` changes (`ImageState::redraw`); what is fixed at start (file, in/out, loop, speed, audio routing, fade-in) is not.

## Group modes (0.46): enter, random, a looping and a shuffled playlist

  Model (`show.rs`): `GroupMode` Timeline, Playlist, `Enter` ("Start first and enter"), `Random`
  ("Start one at random"), `Other(Kept)`; `in_turn()` (Playlist, Random: the group fires the next
  child when one ends), `qlab_number()`. `GroupCue::looping` (written `"loop"`), `shuffle`,
  `no_repeat`, all unwritten when false; `loops()`/`shuffles()` only for a Playlist that isn't a
  slide show (a tick left from another mode does nothing), `draws()`. Loop and Shuffle are
  options of Playlist, not modes: they combine, a slide show and `crossfade_into_next` key on
  `== Playlist`, and an older NewQ then plays the group once in order (and drops the ticks on
  save) instead of refusing it; Enter and Random are modes (an older NewQ reads the cue as
  `Unknown`, kept and not played).
  Draws (`engine/draws.rs`, pure): every choice is SplitMix64 of (seed, group id, count, n):
  `pick` (Random; `no_repeat` = rounds of `order`), `order` (a pass's Fisher-Yates; a pass never
  starts with the child the last ended with: the first is swapped with a middle one, never the
  last, so no chain back through the passes; two children keep pass 0's order; `join` false, a
  shuffle that doesn't loop, is each pass's own shuffle). The draws are of the armed children at
  the time: arming, disarming or adding a child part way through a no-repeat round can repeat
  one or leave one out in that round. `Draws { seed,
  counts }` on `Engine::draws`: a random group's count is how many times it was fired, a shuffled
  playlist's how many passes it began. The seed is `Draws::fresh()` per `Engine::with_parts` (a
  new order each run), 0 in `for_tests` (`set_draw_seed`); `sync_lists` lets go of the counts
  of groups no longer in the show. It travels in the heartbeat
  (`network.md`); `take_list_state`/`restore_list_state` put it aside for Test Mode; the audition
  is its own engine. `group_first` (what firing would start: the pick, the next pass's first, the
  first), `group_next` (playing: this pass's next, or a loop's next pass's first) for the cue
  list, the inspector and preloading (`starts_with`, `playing_next`).
  Engine: the `Group` arm of `start_with` makes `GroupState::children` the pass's order (Random:
  `[pick]`, `active.duration` the pick's; shuffled: `shuffled()`), with `looping`, `shuffled`,
  `played`; `advance_groups` fires `in_turn` groups' next child, and past a looping one's last
  (`rounds`) takes the children afresh (shuffled again), `next = 0`, fires the first where the
  last ended (`chain_backdate`) — or ends it when its children's times this pass add up to
  under `MIN_LOOP_PASS` (0.1 s) and says so. `GroupState::played` is summed by `credit_loop`:
  each child's whole time where it comes to its end (`completed_follow`'s `credits`, its
  `elapsed` capped at its length, so a frame stall or a child that starts and ends between two
  ticks counts in full), and the pre-wait of each child that started (`start_with`, its action
  ran, instant cues too: a "send every second" loop goes round); one that failed or never
  started counts nothing. A crossfade into the next child follows the pass's order
  (`crossfade_next`, `shuffled_crossfades` for the auto fade-out; `crossfade_to` is the check;
  `crossfade_into_next` is None for a shuffled group, so `cue_duration` counts no overlap there).
  Stop, fade-out and Stop all remove the group first, so a loop never goes round again.
  `cue_duration`: a loop `Some(None)`; Random the children's length when all are equal; Enter
  its first child's; Other 0. Enter: `Show::entered_group`, `is_enter_group`, `go_from` (what GO
  fires from a playhead, inside an entered group the first armed child from there), `next_go`
  (the next place GO goes through: the next armed child, after the last the cue after the group),
  `chain_end` (the last cue firing one starts through continues, into an entered group by its
  first child; its step `chain_next`, the whole chain `go_chain`, which the preload's playhead
  walk follows; the auto-follow preload takes an entered child's `next_go` too): `go_playhead` puts the playhead on `next_go(chain_end(fired))`, so a chain that
  leaves the group never leaves it on a cue already playing. Ruling: an entered group's own
  continue is never followed (`fire_next` returns, the preload walks stop; kept in the file, the
  inspector greys it with `ENTER_CONTINUE_WORDS`); its children's continues are, to `next_go`
  (other groups' children still never chain). `go_plan`, `Command::will_start`, the preload
  walk, the header's, the new interface's and the web page's "next" use them, the Operator
  view's THEN list (`modern::upcoming`: `next_go(chain_end(i))`), a GoTo control cue
  (`playhead_for`), and Test Mode's ceiling (an entered group's own continue doesn't chain). An
  entered group with no armed child logs that the chain stops there. `Engine::
  keep_playheads_on_stops` (each drawn frame and `sync_lists`) moves a playhead off a child that
  is no longer an entered group's (a mode change, an undo). The cue list's Continue column
  (`continue_shown`) leaves out an entered group's own continue and shows its children's.
  Templates take only a cue that `plays_here`. In `ui.rs` the
  playhead follows `Show::playhead_for` (keeps a child of an entered group, else its top cue:
  select, moves, grouping, deletes) and Next/Previous `playhead_step` (through an entered group's
  children, `playhead_stop`); collapsing keeps it, and `marks_playhead` marks a collapsed group's
  row when it is on a hidden child. Groups don't nest: a group inside a
  playlist is a Start control cue. Tests: `engine/groups_tests.rs` (fixed ticks and seeds),
  `engine/draws.rs`, `net/play_tests.rs` (`World::with_group`), `audition_tests.rs`,
  `qlab/tests.rs`.

## Part of the `src/app.rs` / `src/ui.rs` entry: layers, copy and paste

  Layers: `MediaCue::layer` (higher on top; `Engine::layers` sorts by it); with `Show::own_layers` (new shows; a file without it, from 0.18.0 and before, has it off and replaces everything on the display as it did) `apply_entry` replaces or fades only the cues on the entering cue's own layer and display (`layer_no`, `ActiveCue::own_layer`), a dip's matte replaces all. The children a "start all together" group fires share the display (`together`): the group records them in `Engine::together_for`, read at each start attempt (a start can wait for its file and come back) and removed when the start ends, so a child fired on its own later replaces as usual. Copy and paste: `UiState::clipboard`, `Show::copy_cues` and `Show::paste_cues` (new ids, display/audio output mapped to the pasting show's); Ctrl+C/X/V are `Event::Copy/Cut/Paste`, handled in `keyboard` after the typing check.

- `src/speed.rs`: keyframed playback speed. `SpeedMap` integrates a cue's speed
  (`MediaCue::rate`, an `Animated`) into file time and back; `Stretcher` is a
  WSOLA time stretcher the audio reader runs along a `SpeedPlan`; the video
  reader (`video.rs::read_at_speed`) picks frames by the same plan. A steady
  speed still uses FFmpeg's `atempo`/`setpts`. Loops follow the plan too: the readers
  see the passes as one run of frames, and `ActiveCue::pass_len` is then in the
  file's seconds (`pass_time` maps the cue's time into them).
- Animated geometry: `show::Motion` (six optional `Animated` tracks on
  `MediaCue::motion`, evaluated in `Engine::tick`); a fade cue's `geometry` ramps an
  `ActiveCue::live_transform` (`LiveTransform`) that then wins over the tracks.
  Fade cue `matrix` targets set `VoiceShared::xp_target/xp_rate` (up to
  `audio::MAX_FADEABLE` crosspoints, kept in `Matrix::keys` order); `mix_voice`
  moves the gains per buffer. Silent crosspoints are kept in the matrix for this.

- `src/fx.rs`: cue effects. `show::Effect` (kind and up to four `Animated`
  numbers, each a value or keyframes) is on `MediaCue::effects`. `fx::VideoFx::at`
  turns the picture effects into the numbers in the compositor shader (blur,
  sharpen, pixelate, negative, vignette in `gpu.rs`, one pass, a test renders them);
  the sound effects (`AudioChain`: biquad EQ/filter, compressor, echo, freeverb)
  are built when a voice is, kept in step with the show by `FxShared` atomics
  that `Engine::tick` sets from the cue's time, and run per frame in
  `audio.rs::mix_voice`. `render.rs::FrameTimer` and the mixer callback's load
  feed the status-bar warnings.

## Part of the `src/remote.rs` entry (a run of other files' notes): clock and timer text

  `src/live_text.rs`: clock and speaker timer text (the engine redraws the
  picture as the shown time changes; the renderer re-uploads on `version`).

## The shader cue (gaps plan, "live and generated pictures")

  `src/show/shader.rs`: `CueKind::Shader(ShaderCue { params: BTreeMap<String, ParamValue>, media })`
  (`"Shader"` in `compat::KNOWN_KINDS`); the file is `media.file`, so `media()`/`media_mut()`,
  relink's `apply` and `refresh_missing` see it; `CueKind::linked_media` (file media or a shader)
  is what the manifest, the media order, `relink::missing*`, the Media manager window, collect,
  the Media page count and `cue_mark` use; `file_media` (FFmpeg's) is unchanged, and
  `manifest::is_model_part` takes `.wgsl` (no FFprobe facts). `declared` reads
  `// @param name float|color …` (at most `MAX_PARAMS` 8; finite, min ≤ max), `prelude`,
  `EPILOGUE`, `program`, `uniform_bytes` (time, speed, resolution, 8 vec4; 144 bytes).
  `FadeCue::shader` (unwritten when empty) moves parameters. Engine: `engine/shader.rs`
  `ShaderPlay` in `ImageState::shader` (held like a picture; `holds`), file read on a thread
  through `local_file` (R20), `PreparedKind::Shader`; each tick the uniforms are set from
  `elapsed - lead` at the cue's speed (`SpeedMap` when keyframed), the display's size (capped at
  4096) and the parameters (fade ramps in `ShaderPlay::live`, stepped with the timeline clocks);
  `frame` counts changes. `LayerSource::Shader`; `plays_shaders`. The compile error is told once
  as a message (`crate::shader::status`). Tests: `engine/pictures_tests.rs` (fixed ticks: time,
  speed, size, a fade halfway, a pause; a missing file), `show/pictures_tests.rs`.
- Buses' levels (`src/engine/buses.rs`): `Engine::buses_tick` (after `screens_tick` in `tick`) gives
  the mixer `MixPlan::of(show)` and each bus's level; a bus follows `AudioBus::level_db` until a fade
  cue with `FadeCue::bus` moves it (`bus_fade`, from the `CueKind::Fade` branch; the fade cue keeps
  its own time as any fade does). It then keeps that level through *Stop all* until another fade,
  `reset_bus` (*Put back*) or `show_opened`. The ramp keeps to its fade cue's own time
  (`BusLevel::owner`: `ramp_at(ActiveCue::elapsed)`, so it stands with a pause, a timeline's
  clock and a shared clock); a fade cue that stops part way (stopping, or gone with its time short
  of its end) leaves the bus where it was (`Param::hold_here`). A timeline seek gives the chase's
  `Chase::buses` to `chase_buses` (the rest of a fade under way follows the run's clock through
  `BusLevels::steps`). `sync_mixing` (the
  plan to the mixer) runs at the top of `tick`, in `load_ahead` and in `fire`, so a voice is made
  for its bus from the first (a bus new to the mixer starts at the show's level and mute,
  `BusPlan::start`). Tests: `engine/buses_tests.rs`.
- Fade curves: `Curve::EqualPower`, `Exponential`, `Logarithmic` and an untagged `Other(Kept)` (an
  S-curve here). `Curve::ALL` (keyframes, screen moves) is still Linear and S-curve; `Curve::FADES`
  is what a fade offers. A sound's level is a `Param::level` (`volume` everywhere it is made):
  with a curve that is `in_gain` (equal power, exponential, logarithmic) its ramp moves the gain, not the dB
  (`show::gain_to_db`): equal power a sine, exponential t⁴, logarithmic t (-3, -24 and -6 dB half
  way into a fade from silence); Linear and S-curve still move the dB, as before. `Curve::value`
  is the one sum, used by `Param::advance` and the timeline's chase (`Track::level_db`); a fall is
  the rise played backwards.

## Image sequences (gaps plan)

  `MediaCue::sequence` (`media/sequence.rs`, notes in `media-and-streams.md`); `files_used` (the
  file, or every frame), `probe_file` (the first frame), `as_read` (a probe of it made the
  sequence's). In `decodes_like`. The engine never probes the pattern: every probe of a cue's
  media goes through `probe_file` + `as_read` (`prepare_from`'s callers, `seek`, `start_with`'s
  reading, preloads, the timeline's jumps and rounds, `cards::take_up`, `Engine::media_probe` for
  the inspector), and `cue_duration` takes a sequence's length from it alone. `cards.rs::
  local_media` is where a cue's media is on this computer: `local_file`, or for a sequence
  `net::media::local_sequence`, worked out on a thread and kept per (pattern, start,
  count) (`SeqFrames`, least used dropped past `SEQ_FRAMES_KEPT`; see `network.md`); `tend_cards`
  uses it for a sequence's card. `MediaCue::sequence_here` is the sequence played (its file a
  pattern); `prepare_from` refuses an `unreadable_sequence`. `bulk_edit`: `sequence` is in `OWN_WHOLE_IN_KIND` (never spread).

## Object audio (gaps plan): `show/room.rs`, `engine/place.rs`

- Model: `AudioOutputConfig::speakers` (`Speaker`: device channel, `at` [x, y up, z] metres, the
  3D stage's coordinates, a name), `AudioBus::placed: Option<Placed>` (`Panning` Dbap/Vbap/untagged
  `Other(Kept)` = DBAP here, `rolloff_db` default 6), `MediaCue::place: Option<Place>` (at, spread;
  None = 0,0,0), `FadeCue::place: PlaceTarget` (x/y/z/spread each optional). All unwritten at
  default (`show/room.rs` tests). `Show::room_of(bus)` is the one resolver (None when not placed or
  its output, else the first, has no speakers: then an ordinary bus); `placed_speakers` keeps each
  channel < 64 once.
- Engine (`engine/place.rs`, run in `tick` after `screens_tick`, before `buses_tick`): `Rooms`
  keeps a `Panner` per placed bus, rebuilt only when its speakers or panning change (compared by
  bits; VBAP's at most every `REBUILD_EVERY`, 200 ms, while a speaker is dragged), without the
  speakers on channels the device lacks; `pan_one` pans one cue by the bus its voice was made for
  (`Voice::bus`: an edit of the cue's bus while it plays doesn't move its sound, and a cue taken out
  of the show keeps its place); per `ActiveCue`, `pan_sent` (place bits, bus, layout generation, `Voice::id`, a serial
  never reused) so gains are worked out only when something changed. `live_place:
  Option<LivePlace>` once a fade cue moved it (four `Param`s, each with its own `owners[k]`, so a
  fade of z doesn't rewind another fade's move of x); the bus pattern: owner (the fade cue's
  instance) → `ramp_at(its elapsed)` (pause, timeline and shared clocks for free); owner stopping
  → hold; owner gone → at its end if it got there, else held. With no owner (a seek's chase, a
  heartbeat's), `Param::step` on the run's clocks (`ActiveCue::follow` covers it). `place_now`,
  `places_on` for the UI. A clip a timeline restarts (a new instance) starts from its own place,
  as its geometry does.
  Tests `engine/place_tests.rs` (real tone, `ManualMix`, 10 ms ticks = 10 ms buffers, within
  what the decoder queued): a 1 s move across two speakers (half way, each speaker as DBAP
  designs it for where the sound is, within 0.5 dB), paused/Stop all, two fades moving different
  parts at once, a timeline's pause and GO (its sound started before its clock runs), a seek past
  and into a move and into two moves of different lengths, a late joiner (each part on its own
  time; back at its own place when the primary has it there), a bus edited while it plays (both
  ways), a speaker on a channel the device lacks (no share lost).

## Audition (`src/audition.rs`, QLab's Audition)

  **The seam: a second `Engine`, never a flag on the show's instances.** `Engine::for_audition(ff,
  audio)` (`audition: true`, `Outbox::dry()`, instances from `AUDITION_INSTANCES` = 2^48 so no
  texture keyed by instance is shared) plays a copy of the show (`audition_copy`: each audio output
  plain, no EQ/delay/limiter/speakers/computers, at least one; cues auditioned by hand armed and
  their pre-wait 0; `by_hand` is forgotten once nothing auditions). The copy is cloned every
  `RECOPY_EVERY` while auditioning: a cost on big shows. Chosen because the house is read from the show's engine alone (its `active`,
  `layers`, buses, net gate, playhead, Test Mode, autosave, the network): a flag would need a filter
  at every one of those readers. The audition engine's own `active`/playhead/buses/screens/timelines
  make fades, levels, control cues and continues work on its cues only. In it: `sends_here()` is
  false; a send or timecode cue pushes words to `would_send` (`take_would_send`: "would send OSC …"
  from `output::describe`, `timecode_words`) and no MTC runner or LTC voice is made; camera and live
  sound cues are refused (`audition_refuses`, said, continues go on); its `ShowEdit`s are dropped by
  `Audition::tick`; it is never given `on_clock`/`on_code`. `Audition` (in `UiState::audition`):
  `cue` (by hand), `from_here` (`standing_by`: the show engine's `go_plan`, only read), `tick(show,
  epoch, dt)` (the copy remade every `RECOPY_EVERY` 0.25 s while active; another `show_epoch` stops
  all), `keep_open` (the app opens the chosen output ahead, each pass, cheap unless changed),
  `stop`, `stop_waiting`, `stop_all`, `rows`, `said`, `silent_because`, `display` (the last
  visual cue's). The engine is made at the first audition and again when the audition output
  changes (`made_for`); decode sizes are the show's capped at `PICTURE_MOST` 960×540. Tests:
  `src/audition_tests.rs` (sound, fades, sends, from here, disarmed, camera, epoch, copy, prefs).

### Audition, after the review (2026-12)

  - **Never the house's channels**: `house_channels(show, house)` (every cue's pair or matrix, every
    bus's points or speakers, LTC; by the key the house's `AudioOut::device_key` opens it by) and
    `clash` (same card: equal keys, or None and the default device's name, `UiState::
    default_audio_device` from the device scan's `audio::default_output_name`; and overlapping
    channels) set `Audition::refused`: nothing is fired, the window and Settings say it in red.
    Worked out in `ready` and in `tend` (each pass, again only when the revision, output or default
    changed).
  - **The copy** is made only when the show's epoch, `UiState::show_revision` (bumped in `draw`
    when the serialised show changed) or the picture wish changed (`copied`, `copies` for tests),
    and at each audition (by hand changes what is armed).
  - **No picture wanted** (`tend`'s `pictures`, `set_pictures`; the window closed, its picture off,
    previews off or Paused): `strip_pictures` makes a film an Audio cue (a Wait of its length with
    no sound) and a still/title/shape/shader a Wait of its time, by the house's probe
    (`Engine::probe_info`, `ProbeCache::peek`) or its own. Decided at each cue's start: a film
    already playing keeps its picture.
  - The audition engine never prepares a camera or live input (`update_preload`, `load_ahead`); idle,
    `Engine::let_go_of_ready` drops what it kept ready (no FFmpeg left). `retry_failed` is called on
    its `AudioOut` by the app's device scan. Device opening stays on the main thread, in `tend` when
    the setting changes (and at start), as the house's outputs are opened in `sync_audio_outputs`.
  - The shader runner is started for the audition's shader cues too.

### Audition, after the second review

  - `house_channels` -> `HouseCard { key, name, channels }`: armed cues only, a bus's channels only
    when an armed cue plays on it; `name` is what the house's open device calls itself
    (`DeviceStatus::name` without " (muted)"). `clash(cards, out, name)`: same key, or the same
    name, the audition's being its own open device's (`audition_name`), else the one chosen, else
    the scanned default; a house default with nothing open takes the scanned default's name.
    A refused output is never opened (`ready` skips `sync_placed`); `tend` stops a running
    audition the moment it becomes refused (`stopped`, said in red).
  - Copies at most every `RECOPY_MOST` (0.25 s) while the show keeps changing. `UiState::set_json`
    is the one setter of `json` (it bumps `show_revision`: `draw`, the follower's put-back,
    `took_synced_show`, a test's stash); `refresh_json` for the app while auditioning and the
    window isn't drawn.
  - `ui::audition_pictures_wanted`: the window open and neither its picture nor the previews off;
    never the governor's level. A still held as a wait shows no length (`HOLD_FOREVER`).
  - `ui::stop_everything(show, engine, st, HouseStop)` is every house stop-all and panic
    (`Action::Panic`, the presenter remote's fade, `Command::StopAll`); it stops the auditions. A
    locked follower: Esc is `AuditionStopAll`, a `Panic` that reaches the filter becomes one.

### Audition, after the third read

  - `tend(show, house, revision, ...)`: the revision is given (a refusal isn't a pass late); another
    audition output chosen while one plays stops it (its clash is no longer looked at). `ready`
    works the clash out again once its device is open, before anything fires (`audio_for_test`
    makes the engine's output in tests). `house_channels` counts the house's playing cues too,
    armed or not. `trouble()` is the status bar's: stopped, or refused when one was asked for
    (`asked_refused`); both go when the clash is put right. `Command::Reset` stops the auditions.

## Cue templates and Paste properties (`src/show/props.rs`)

  `Show::templates: Vec<Cue>` (serde default, unwritten while empty, `compat::lenient_vec`: an
  unreadable one is left out; one of a later kind reads as `CueKind::Unknown`, is kept and written
  back and never used). `make_cue` = `plain_cue` (NewQ's own) + `apply_template`: the template's
  clone with the new cue's id, number, name, parent, list, hotkey, MIDI note, timecode and clock,
  its file, sequence and slide times, a fade's / stop's / control's target (a bus fade keeps the
  template's bus), a screen cue's screen, a shader's params, a group's timeline and slides, a
  control cue's timeline/clips/at/loop_from, a Video's or Audio's start/end, `extra`, a camera's
  device and mode and sound_input, a live-audio device, and a text's source always (its words
  too unless both are static); `strip_own` takes the same out in `set_template` and again in
  `apply_template`, and a timed source's (`props::timed`: a timeline clip or a slide) pre-wait
  is 0. Structural cues use `plain_cue`: Test Mode (its shows also drop `templates`), soak,
  net trial, `new_timeline_group`, slide shows, `group_cue`. `templates` that isn't a list
  reads as none (`props::lenient_templates`); a
  display, audio output or bus the show lacks falls back to the cue's own (`Known`). A control cue
  still named for its action takes the template's action's name. `set_template` strips what is a
  cue's own (also a group's slides and a shader's params); `new_template` starts from `plain_cue`; `reset_template`. Load sanitizes templates'
  numbers and counts their ids in `next_id`. Paste: `PropGroup` (Triggers, Time, Levels, Geometry,
  Effects, Colour, Notes); `applies` = both kinds have the tab (`parts_of`) and both are media or
  both fades; `Show::paste_properties` copies typed fields per group (Time's in/out only onto the
  same `CueType`; speed only between Video/Audio/Shader; effects filtered to what the target can
  have, keeping the target's of a class the source can't have; `paste_properties_from` with
  `Source { same_show, timed }`: from another show the target keeps display, also_on, audio
  output, bus, channel and matrix; Triggers skip pre_wait for a timed source or target and
  continue onto a group's child). Never pasted: hotkey, MIDI
  note, timecode, clock, a group's mode and its Loop/Shuffle/no-repeat ticks (Basics; a group
  template keeps them). `media_field_parts` (test) destructures every `MediaCue` field, so a new
  field must be given a part. Tests: `show/props_tests.rs`.

## Fonts and rich text for text cues

  `src/show/text_style.rs`: `TextFont { family, weight }` (unwritten at default: empty = NewQ's
  own font, or the font file's first family), `TextSpan { from, to, bold, italic, color, size }`
  (ranges in **characters**, not bytes; `size` a multiple of the cue's; each set field an
  override), `TextOutline { color, width }` (fraction of the size), `TextBox { color, padding }`.
  On `TextCue`: `italic`, `font`, `spans`, `outline`, `letter_spacing` (fraction of the size),
  `line_spacing` (multiple, 1 = as before), `background`, each `serde(default)`, unwritten at its
  default, and the kinds read by `compat::lenient`/`lenient_vec` (a wrong value is the default; an
  unknown span field is dropped). `bold` keeps its meaning (the font's bold face; thickening where
  there is none, which NewQ's own font never has). Spans are tidied through one style per
  character (`per_char`/`from_chars`: overlaps, past the end, inverted, NaN sizes all harmless);
  `restyle` (the toolbar), `follow_edit` (typing keeps spans on their words: common prefix and
  suffix, bounded by the box's cursor when known; typed characters take the style of the one
  before). **The font file is the cue's
  `media.file`** (as a shader's is): `CueKind::linked_media` returns a text cue's media when it is
  set, so the manifest, media order, relink, the Media manager, collect and the missing count all
  take it; `manifest::is_model_part` takes ttf/otf/ttc/otc (no FFprobe facts); `media_dialog` has a
  Font filter for Text. `bulk_edit` doesn't spread `file` (own) nor `spans` (`OWN_WHOLE_IN_KIND`),
  and spreads `font.family` only to texts with the same font file (`Change::font_file`).
  `Action::SetCueFile` on a text clears its family unless the new file is already read here and
  has it (`fonts::keeps_family`; the file isn't read on the UI thread). Templates' files (a text
  template's font) are in relink (`missing_files`, `apply_found`) and Collect
  (`relink::collect_files`), and saved relative to the show; not in the manifest (a template isn't
  played; a cue made from it lists the file).
  Templates and Paste properties: the look (font, font file, size, colour, bold/italic, shadow,
  outline, spacing, box, alignment, wrap) is style: `strip_own` keeps a text's file,
  `apply_template` gives a new text the template's file; `spans` go with the words (a plain text
  takes a plain template's words and spans; a clock's are cleared). `props::PropGroup::Style`
  (`paste_text_style`, text onto text only; destructures `TextCue` so a new field must be placed).
  `src/fonts.rs`: `bundled()` (egui's, the fallback chain), `system()` (fontdb scan, once; `warm`
  on a thread, `system_if_ready` for the UI; a scan that panics is remembered as no fonts),
  `file(path)` (a font file's `Library`, cached by path, length and time; let go after 10 min
  unused; a file out of reach is drawn from what was read of it), `Library::face` (fontdb's CSS match; `fake_bold` when nothing within 150 of the weight
  asked, `fake_italic` with no italic face), `faces_for(font, file, used)` -> `Faces` (the styles
  the letters use, the regular always, then the bundled fonts; `fell_back` says why it is NewQ's
  own), `Faces::own()`, `missing_family`, `look_at_file` (the inspector's: on a thread through
  `net::media::local_path`, again after 2 s, doubling to 30 s only while the same readable fonts
  are found; one not readable yet stays at 2 s; a read that panics is unreadable and backs off;
  `look_with` takes the reader, for tests; forgotten after a minute unasked). **Memory:** a font
  file is read whole once (`std::fs::read`) and every face of it is a `SharedFace` (self_cell
  over the shared `Arc` bytes); the show font file's database holds the same copy (loaded with
  `load_font_source(Binary)`). **Maps:** fontdb's `memmap` feature is on (its default) so the
  system scan maps each installed file only while it parses it (`load_font_file_impl` drops the
  map at its end); NewQ never calls `make_shared_face_data`, so no map is kept, and a
  `Source::SharedFile` is read as a file all the same. A kept map would be SIGBUS when a share
  drops. **Known limit:** one glyph per character, no shaping: ligatures, ZWJ emoji, Arabic
  and Indic scripts don't join (a shaper such as rustybuzz would be needed).
  `src/text.rs`: `render(cue, size)` / `render_with(cue, size, font_file)`; per character a `Look`
  (face, fakes, colour, scale; the scale `capped_scale`d so no glyph is over twice the picture:
  ab_glyph allocates the whole glyph box, and an OOM is no panic; a glyph off the picture isn't
  drawn); layout as before with letter spacing (none after a line's last
  letter) and per-line height by its largest size; background box, then shadow, outline (a
  coverage mask, a Euclidean distance transform over the letters' box, `outline_mask`), fill. A
  cue with no new settings and no font is drawn exactly as 0.45.0 did: `text/legacy.rs` is 0.45.0's
  renderer word for word and `an_old_show_draws_exactly_as_before` compares bytes. Engine:
  `drawing_key`/`live_key` use `text_key` (every field named) and the font file's place here;
  `text_font` (`local_file`, R20) for the first picture, `font_now` (cached by the finder's
  `generation`) each tick, so a font file arriving on a follower redraws the cue; drawn on the
  `text-render` thread, only when the key changes (a clock: once a second); a thread that died
  (`take_drawn`: disconnected) is given up, its key kept, so the next change is drawn. `live_text::resolve`
  clears spans (a clock or timer is all the cue's style). UI: `ui/text_cue.rs` (Basics: `words`,
  the toolbar over the text box, which reads the box's selection from its `TextEditState` so it
  still applies after the box lost the focus, a `layouter` showing the spans; Style: `style`, font
  family combo with search, style combo, font file Add/Change/Remove, letters, outline and box;
  `font_trouble` in both tabs; `font_chip` in the status bar for a family missing here). A
  display computer's fallback is said only on that computer (its own inspector/status bar).
  Tests: `show/text_style.rs`, `fonts.rs`, `text/tests.rs`, `show/props_tests.rs`
  (`a_texts_style_pastes_…`), `net/store/tests.rs` (`a_text_cues_font_file_reaches_…`),
  `ui/text_cue_tests.rs`, `engine/text_tests.rs` (a font arriving redraws once, a timer held
  still and restyled, dead drawing threads), `relink.rs` (`a_text_cues_font_file_is_…`,
  `a_text_templates_font_file_is_…`), `bulk_edit.rs`, `ui.rs` (`a_font_file_given_to_a_text_…`).

## Blend modes and masks (`src/show/masks.rs`, `src/engine/masks.rs`; Dec 2026)

  Model: `MediaCue::blend` (`BlendMode`: Normal default and unwritten, Add, Subtract, Multiply,
  Screen, Overlay, Lighten, Darken, Difference, `Other(Kept)` drawn as Normal: `here()`, `code()`)
  and `MediaCue::mask` (`CueMask`, unwritten when empty, read by `compat::lenient`: `shape:
  Option<MaskShape>` { `kind: MaskKind` Rectangle/Ellipse/`Other(Kept)` (masks nothing), x, y
  (middle from the picture's middle, shares), width, height, feather (share of the shorter side),
  invert }, `picture: Option<MaskPicture>` { `from: MaskFrom` File(path)/Cue(id)/`Other(Kept)`,
  `channel: MaskChannel` Luma/Alpha/`Other(Kept)` (luma here), invert }; each struct has a
  flattened `extra`, so a later NewQ's fields are kept (not only its kinds)). `MaskShape::safe`
  (finite, within `MASK_MOST_*`). Mask files: `Show::mask_paths` (cues', once),
  `mask_paths_mut` (cues and templates: relative on save, absolute on load),
  `template_mask_paths`. Paste properties: blend and masks are **Effects** (the picture's look; the
  mask file with them, as a text's font file is its Style; a track matte only `same_show`, else the
  target keeps its own picture); `strip_own` drops a track matte (a cue's own) and keeps a mask
  file; `paste_cues` maps a matte to the pasted cue, keeps it within the show, drops it from
  another. `media_field_parts` gives both a part. Tests: `show/masks_tests.rs` (old show loads
  and saves byte for byte, defaults unwritten, a newer NewQ's mode/kinds/fields kept and drawn as
  none, an unreadable mask is none and the cue plays, safe numbers, relative paths),
  `props_tests.rs`.
  Engine: `ActiveCue::mix` (`CueMix { blend, mask, image: MaskImage }`, on the ActiveCue so a card
  turning into a film keeps it), followed each tick in the media block (`CueMix::follow`) for
  Video and Image kinds; `MaskImage` looks the file up through the finder by generation
  (`font_now`'s way, R20: not read before `Local::Here`), reads it on a "mask-reader" thread
  (`read_mask`: the `image` crate, PNG/JPEG, at most `MASK_MOST` 4096 either way), says a failed
  read once as a problem and tries again after 5 s. Not ready = nothing shows through it.
  `LayerRef` has `cue`, `mix`, `matte` (the instance of its track matte here) and `is_matte`
  (`find_mattes`, after the sort: the latest instance of the named cue on this display; a cue
  can't be its own; two that name each other are neither's matte). `LayerRef::carded`: a cue
  showing a card (its own file or its mask file not here yet) is drawn whole by the app, but its
  matte is still kept off the display; a matte that shows a card counts as not there.
  After review (Dec 2026): `start_with` sets `ActiveCue::mix` (from `Engine::mask_preloads`,
  filled by `preload_masks` from `update_preload`'s `wanted`, else read from now), so the first
  frame is masked; `masks::matte_trouble` says a gone or circular matte at GO. `MaskImage`:
  the named path kept (no clone a tick); a file not here (`away`) shows the same card as a
  missing own file (`tend_mask_cards`, `cards::draw_card_on_thread`), said once; a failed read
  or a reader that stopped records `failed` (tried again after `READ_AGAIN`), said once a run;
  a file changed on disk (len + mtime, looked at every `LOOK_EVERY`) is read again. An
  unreadable `mask` value is kept whole (`CueMask::unread`, `read_mask_field`/
  `write_mask_field`), masks nothing, written back as read. Paste never makes a matte cycle.
  Second review (Dec 2026): `show::masks::would_cycle_by` is the one walk for rings of any
  length (`Show::matte_would_cycle`; `find_mattes` over the display's layers, `matte_trouble`,
  the chooser, a paste); a ring's cues are drawn plain (`LayerRef::matte_cycle`) and are no one's
  matte. `MaskImage` never stats on the tick: the reader stats before it reads, and a change is
  looked for by a "mask-look" thread every `LOOK_EVERY` (`Look`, a test puts in one that
  blocks). `CueMix::taken_at_go` lets a preload's trouble be said at GO. While away, the finder
  is asked again every `AWAY_EVERY` so the card's percentage moves. Pictures are shared between
  cues through `READ_PICTURES` (by file and how it stood, `Weak`). `LayerRef::mask_card`: the
  card has its own texture key in the app (`card_key`). Not preloaded: text, shape and shader
  cues' masks (`update_preload`'s `wanted` holds only `preloads()` kinds); theirs is read from
  GO, and nothing of the cue shows till then. Tests: `engine/masks_tests.rs` (read and followed live, unreadable said, on
  its way not read until here, a matte found and kept off).
  Network (`network.md`): mask files are in `manifest::listed_paths` (via `Show::mask_paths`) and
  in the media order beside their cue (`order.rs`), so they travel as any cue's file; the
  cue list's not-everywhere mark (`net_media::cue_mark`) still looks at the cue's own file only.

## Content variants (`src/show/variants.rs`, `src/engine/variants.rs`; Dec 2026)

  After the review (Dec 2026): `Cue::played` returns an owned copy with `variants: None` whenever
  the cue follows a set and has a choice, so a resolved cue is never resolved again (a carried
  clip's length); `Cue::played_file` (the path only) is what `cue_duration`, the cue list's
  missing mark, the timeline's waveform read. `Show::variant_high` (unwritten while the ids show
  it) keeps the highest id ever given once a set or choice holding it is removed, so no id is
  reused; past `u32::MAX` `renumber_variants` numbers everything afresh (cues, picks, active).
  Removing a set or choice (`forget_picks`) and a paste into another show clear Set variant
  picks. `called`: `#n` is a place, else a name (any case), else a plain number is a place;
  `sanitize_variants` renumbers repeated ids in order and makes repeated names unique
  ("French (2)"); the Settings name boxes refuse a repeated name (`name_box`, `NAME_TAKEN`).
  Known limit: a cue that fails to read for another reason after this
  path (a bad field elsewhere) reports serde's error at the Value it was re-read from, not at
  the file's line and column.
  After the second review: `follow_show_choices` first lets go of `chosen`/`switched_at` entries
  the show no longer has, then `take_show_variants` (ids only: a rename keeps the choices; sets
  numbered otherwise are taken afresh, which also covers a renumbering past `u32::MAX`); undo's
  `keep_choices` keeps the higher `variant_high` (`keep_variant_high_of`); `switched_at` moves
  in `net_shift_shared` and goes in `net_leave_shared` and `play_switch`
  (`forget_switch_times`); `"variants": null` is None; `renumber_variants` returns its map, maps
  `active` once from its old value, gives a repeated id's references to its first holder and
  leaves cues and picks naming an unknown set alone; `next_variant_ids` returns the map, so
  `add_variant_choice` finds its set by the new id. `variants_ui::apply_show_edits` (the app's
  `ShowEdit`s): Arms first, then switches; `taken` absorbs only when the history had seen the
  show as it was (`History::is_current`), so an Arm in the same pass stays a step. The web page
  names sets and choices by `@id` (`choice_ids` in the state).
  **Strict reading (owner's ruling):** `Cue` deserializes through `#[serde(remote = "Self")]`
  and a hand-written `Deserialize`: a cue whose `variants` can't be read is `CueKind::Unknown`
  (its kind as written, the variants kept in `extra`), never a cue following no set;
  `ControlCue::variant` is strict, so an unreadable pick makes its cue `Unknown` too.
  `VariantPick` (now with `extra`, not `Copy`; `VariantPick::new`). Engine: `chosen` is seeded
  from the show the first time a set is seen (`follow_show_choices`, every computer) and
  changes only by a switch or the heartbeat (the `asked` map is gone); `switched_at` (shared
  time of each switch here) makes `take_choices` pass by a heartbeat stamped before it;
  `take_show_variants` (a follower's `took_synced_show`) forgets the choices when the sets'
  ids or names changed (another show), not for an ordinary edit, so a switch on its way isn't
  undone by the copy sent before it; `clip_choice` gives a clip going round or carried by a jump
  its instance's choice in `update_preload`. Test Mode: `Check::ChoiceAt`, `Obs::choices`.

  Model: `Show::variants: Vec<VariantSet { id, name, choices: Vec<VariantChoice { id, name,
  extra }>, active, extra }>` (lenient_vec, unwritten when empty; ids unique across sets and
  choices, `next_variant_id`; `sanitize_variants` on load renumbers repeats; `active` not among
  the choices reads as the first, `active_choice`), `Cue::variants: Option<CueVariants { set,
  files: BTreeMap<choice, PathBuf>, words: BTreeMap<choice, String>, extra }>` (on the **Cue**,
  not the MediaCue, so an older NewQ keeps it in `Cue::extra`; `compat::lenient`, unwritten when
  None). One set per cue (the README and the module doc say why). `variants::varies(kind)`: File
  for Video (not a sequence), Audio, Image; Words for a static Text; else nothing.
  `Cue::played(choice) -> Cow<Cue>` is the one resolver (borrowed when nothing changes; a text's
  alternative words drop its spans). `Show::choose`, `choices_in_use`, `variant_set_called`/
  `choice_called` (name any case, or a number from 1), `add_variant_set` (two choices),
  `add_variant_choice`, `remove_variant_set`/`remove_variant_choice` (also drop what cues gave),
  `variant_paths`/`variant_paths_mut` (relative on save, absolute on load, as mask files),
  `variant_files` (Media manager rows). `ControlAction::SetVariant` (in `ALL` before the
  timeline ones; `needs_target` false) with `ControlCue::variant: Option<VariantPick { set,
  choice }>` (lenient, unwritten when None); an older NewQ reads such a cue as `Unknown` (the
  hard rule). Templates: `strip_own` clears `variants`, `apply_template` keeps the new cue's;
  `paste_cues` drops them from another show (or a set the show lacks); `bulk_edit::OWN` has
  `variants`; Paste properties never touches them (they are on the Cue).
  Engine: **the choice is taken at start and kept**: `start_with` resolves `original.played(
  choice_for)` before the timeline clip and the dip, and sets `ActiveCue::choice`; the sites
  that re-read a playing cue use that choice (`seek`, `cards::take_up`, the per-tick text
  redraw (`drawing_key`), `timeline_carry` via `played_by`, a clip going round); `cue_duration`
  and `update_preload` (its `as_played`, so a switch lets go of a preload of the old file) use
  the choice in use. `Engine::chosen` (switches the show hasn't taken yet) and `asked`;
  `choice_for`/`choice_in` read `chosen` then the show. `choose` (by hand; gated:
  `Command::Choose` on a primary, nothing on a follower) → `set_choice` (also a command's
  arrival and the control cue) → `ShowEdit::Choose` (`ShowEdit::apply`, used by the app and
  the self-test). `follow_show_choices` (the app each pass after the show edits, and
  `run_remote`): a set seen the first time is taken into `chosen` as the show has it, on every
  computer; after that **the engine's choice changes only by a switch or the primary's
  heartbeat** (never by the show's copy changing: a primary whose show says French plays
  English until its own command's time, as its followers do); on a computer that isn't
  following, a show choice that differs from `asked`/`chosen` (top bar, Settings, undo) is
  `choose`n, so a primary sends it. `PlayState::choices` (the primary's `chosen`, lenient,
  unwritten when empty) is taken by `take_choices` when a follower has done what the primary
  had (`Follower::step`, beside `outside_follow`): a late joiner, another show, a lost command.
  `show_opened` forgets both; `let_go_of_ready` (the audition gone idle) too. Known gap: a late joiner (`net_correct`) starts a missing
  cue with the choice in use, not the one the primary's instance started with.
  Tests: `show/variants_tests.rs` (compat, defaults, kept fields, each kind, paths, ids),
  `engine/variants_tests.rs` (real stills through FFmpeg: a playing cue keeps its file, the
  next start plays French's; a Set variant cue switches before its auto-continue; commands on
  a primary/follower; `show_opened`), `net/play_tests.rs`
  `a_go_right_after_a_switch_plays_the_same_choice_on_every_computer` (`World`, 3 computers).
## Slices in the engine (Dec 2026)

  `src/engine/slices.rs`: `CourseNow { course, rate }` on `ActiveCue::course` and `Prepared::course`
  (then `pass_len` is None); `prepare_left(…, leaves)` (`prepare_from` with none) builds it from
  `MediaCue::slice_plan` for Audio/Video kinds (Elsewhere/Silent/Card too, so the time is right);
  the duration is the plan's total (None while a slice goes round). `course_time_at`/`cue_time_of`
  (steady speed or `ActiveCue::speed`), `slice_place`, `slices_left`, `devamp_course` (called first
  by `Engine::devamp`; sets the leaves the readers follow and the new duration), `take_slices_left`
  (a follower), `file_place` (the waveform's playhead, plain cues too). A course cue is ended at its
  duration only when its last slice was devamped with nothing after it (`Course::ends_by_devamp`),
  else by its readers, so Hold last frame and a timeline's keep decide (tests: `engine/slices_tests.rs`
  `a_sliced_film_set_to_hold_…`, `timeline/tests.rs` `a_sliced_clip_set_to_hold_…`); `scrub_length` is its duration when known; `seek` carries the
  leaves; `cue_duration` counts the plan. `StartAt::slices_left` carries the primary's leaves into a
  cue `net_correct` starts part way. Timeline clips take a course like any start (a held one is
  tested; other run-outs only by the code path). `cards.rs` (a file arriving) and a timeline's jump
  (`timeline_carry`) start the decoders again with the instance's leaves (`leaves_of`). Paste properties: markers with Time, the envelope with Levels, both only
  onto the same kind (`SAME_KIND_ONLY` in `bulk_edit` too); a template drops both (`strip_own`).

## Flags and played marks (Dec 2026)

  `Cue::flagged` (unwritten when false; `set_template` clears it, `apply_template` keeps the cue's
  own), `show::FLAGGED_WORD` (Find matches it as it matches a colour's name), `Show::next_flagged`
  (in one list, going round), `Show::clear_flags`. Played marks are the engine's, never the
  show's: `Engine::played` (a `HashSet<CueId>`) is filled at the end of `start_with` for a cue that
  really started (`!failed`: not a file that couldn't be read, not an empty group; every way of
  starting a cue counts: GO, a group's child, a timeline clip, remote, network). One started held
  (`at.hold`: a parked or scrubbed timeline's clip, a group timeline opened for a seek) carries
  `ActiveCue::unmarked` and is marked once, by `mark_played` after `tick_inner`, when it is let go
  and its run (`run_is_running`: its clip's run, or the group's own) runs. So a clear
  (`clear_played`, gated: `play::Command::ClearPlayed`, the primary's on a show network) removes a
  cue still playing too, until it starts again. `forget_played` is the same here alone (a follower
  given another show: `ShowPart::show`, `net::play::show_identity`/`another_show`, or starting to
  follow). `show_opened` empties it, `sync_lists` prunes it, `ListState` puts it aside for Test
  Mode. A follower marks from its own starts (the same commands); one that joins late lacks the
  marks from before it joined. Tests: `engine/played_tests.rs`, `show.rs` (`a_flag_is_kept_…`, `find_takes_flagged_…`),
  `show/props_tests.rs`.

## Wipes (Dec 2026): `show/wipes.rs`, `engine/wipes_tests.rs`

  Model: `Transition::Wipe`, `Iris`, `ClockWipe` (unit variants, so `Transition` stays `Copy`/
  `Eq` and in `ALL`; `wipe_shape()` → `WipeShape` Line/Iris/Clock; `hands_over()` = Crossfade or
  a wipe, used where a crossfade's hand-over is meant: a group's `crossfade_into_next`, the chase,
  Test Mode's ceiling). `MediaCue::wipe: WipeLook { direction: WipeDirection, soft }` (unwritten
  at its default, `compat::lenient`: a look that can't be read is the default), pasted with Time
  (`props.rs`). `WipeDirection`: eight compass ways (a line), Open/Close (iris), Clockwise/
  Anticlockwise, and `Other(Kept)`; `WipeLook::direction_for(shape)` gives the shape's first way
  for one not its own (a newer NewQ's, a line's way left on an iris); `soft()` 0..`MAX_SOFT`
  (0.5), NaN 0. A later NewQ's wipe kind is `Transition::Other` (fades in, as before); an older
  NewQ (0.27.2 on) reads ours as its `Other`, fades in, and drops `wipe` when it saves.
  Engine: the `(None, t) if t.wipe_shape()` arm of the entry match: `fade_in` > 0 gives
  `EntryAction::Wipe { time, curve }` and `ActiveCue::wipe = WipeRun` (shape, the cue's look at
  its start, `progress: Param` 0 → 1 on `m.curve`), its opacity at base at once and its volume
  over `fade_in`; no time is a `Cut`. A crossfade overlap (`o.secs`: a group's next child, a
  timeline's overlap) wipes over that time when the transition is a wipe. `progress` steps beside
  the opacity (`a.started && !paused`, the timeline's clock by `follow`, `levels_wait`) and is
  dropped at 1. `apply_entry`'s `Wipe { curve }` arm calls `ActiveCue::wiped_from` (`displays.rs`)
  on what a crossfade would fade (not `stopping`: a cue partly wiped off isn't, so another wipe
  can take its other displays). **Ties are per display**: `Screen::wiper` (the wiping instance)
  and `Screen::share`; `full()` leaves wiped screens out; a cue with no screens is given one.
  After tying, `leave_sound`: with a display still fully its own, nothing; every display left
  being wiped (`all_wiped`), `stopping` and its sound follows the wipes; some leaving by a
  crossfade's exit, its sound fades over those as before. `crossfade_from` fades the whole cue
  only when nothing is wiped (else that display's exit + `leave_sound`); `cut_from` clears a
  cut display's tie. `Engine::tend_wiped` (each tick after the cues' loop, before the entries):
  a tie ends when its wipe is over, its wiping cue is gone, or that cue is going everywhere
  itself (a fixpoint: a second GO's end takes the first covered cue); an ended tie's screen is
  gone (`gone_everywhere` removes the cue); a tie also ends when the wiping cue is no longer on
  that display (crossfaded off it, a live edit). Otherwise `share` = the wiping cue's
  `fade_share()` × its exit level on that display, times that cue's own share there, down the
  chain (depth 16). `fade_share` is its opacity over `fade_base`, the level it had when it
  first began to fade out to stop (`fade_out_and_stop`, or `note_fade_base` for a ramp that
  goes down while stopping: a dip's or a display leaving's level-holding ramp is not a fade),
  0 once faded, so a second fade or the end of the ramp never brightens what it covers; a
  covered cue fading out to stop itself (Stop all with a fade) keeps share 1, its own fade
  being its level. Mattes are never wiped (`!is_matte()`). `timeline_carry` resets the wipe
  fields; `wipe_gain` is 1 when no tie is left. `level_on` multiplies the share in, and the voice
  gets `wipe_gain` (all wiped: the wipes' progress from 0 dB to silence × share, the most of its
  displays; else 1) on top of its own volume, so an operator's fade or stop of a covered cue
  still works, and a held or paused wipe holds both. The stopping-and-not-ramping removal skips
  a cue under a wipe; content ending under a wipe (a film, a held still's time, after an
  automatic fade-out too) is followed once (`wipe_ended`) and held (`held`, its last frame)
  till the ties end, then goes from every display (`wipe_ended` drops it: no second end). Left as they are (the review's 7 and 8): a wiping cue dimmed by a fade cue
  without stopping doesn't dim what it covers; a timeline seek models no wipe (`timeline.md`).
  Also not done: a cue covered while its own wipe in runs shows its own wipe, not the inverse.
  `LayerRef::wipe` (`WipeRun::at`) → `LayerMix::wipe` (`compositor-and-displays.md`). Tests
  (`engine/wipes_tests.rs`, text cues, the test's `dt`): each shape at its level from the start,
  on the S-curve at ¼ and ½, the old one wiped off (inverse, same progress) with its sound
  falling, gone on the tick the wipe ends; the wiper stopped (it goes), faded (it fades with it),
  held (it holds, sound too); a second GO mid-wipe (wipe, crossfade) takes it by its end; a
  covered film ending mid-wipe holds its last frame, also one already fading itself out (real
  media); two wipes on two displays, one after the other and together; wiped off one display and
  crossfaded off the other, either order (sound fades); an operator's fade under a held wipe; a
  fade down a chain of wipes; a level-holding ramp is not a fade; a film on two displays ending
  under a wipe on one goes from both; a faded wipe's cover stays faded; a second fade-out
  doesn't brighten it; Stop all with a fade fades it once; the wiping cue crossfaded off its
  display takes it with it; no time cuts; a pause holds it; one display of two; a playlist group starts the
  next early and wipes over the last. `show/wipes.rs`'s tests: serde both ways, an old file and
  the default unwritten, a newer NewQ's direction/field/kind kept, the shape's own ways.

## Override masters (`src/masters.rs`, `src/engine/masters.rs`; Dec 2026)

  **Per run, never the show's** (the owner left it to the agent; the brief leaned this way): a
  show opened or a new one (`ui::load_into` → `Engine::masters_reset`) starts every master at
  normal, so a level pulled down one evening is never saved into the next; `show_opened` (also
  called by Test Mode's end) does not reset them. Pure model `masters.rs`: `Master` (Sound,
  Picture, `Output(AudioOutputId)`, `Display(OutputId)`), `Fader { level, off }` (dB from
  `LEAST_DB` = `MIN_DB` to `MOST_DB` +10 for sound, 0..1 brightness for picture; `off` = mute or
  black), `Masters` (entries only while away from normal or gliding; `set`/`reset`/`clear`,
  `tick(dt)` (a display's or output's master the show hasn't got is kept, so Test Mode's show
  standing in doesn't lose the user's; `warning` leaves it out), `moving`, `now`,
  `sound_gain(output)`, `picture_level(display, source)` (a sub display takes its source's too),
  `away()` by the setting (the warning), `mark` (bumped per change), `follow(list)` (a follower:
  listed set, the rest reset)), `MasterNow` (the wire form), `find(show, &remote::MasterRef)`
  (place from 1 or name, any case, `_` for a space), `warning(show, away, panel_pointer)`. Every
  change glides linearly in the multiplier (gain or brightness) from where it is over `RAMP`
  (0.25 s), on each computer by its own clock: **never in `tick`**, but by
  `Engine::masters_glide(dt)`, which the app's `play_tick` calls first with its own pass's dt
  (so a follower's shared time put right neither holds nor jumps a glide; a paused show's
  masters move); `take_moving` ORs every step since it was last asked (the end is drawn).
  `sound_masters()` is a snapshot of the tick (`SoundMasters::of(voice, own_output)`: a voice on
  a bus by `Voice::bus`'s output, else the cue's, else `AudioOut::first_output`), worked out from
  the voice there when its gain is set, and every start (`tick_inner`'s Video and Audio starts,
  `apply_seek`'s seeks and take-ups) sets the gain **before** `set_paused(false)`
  (`a_voice_is_let_go_at_its_gain_with_the_masters` records it, `Voice::gain_at_start`); it
  multiplies the per-tick `set_gain`, and `master_gain` the first gain
  of a voice made (`prepare_*`, `engine/live.rs`); and the mixer starts a voice's first buffer
  at the gain set by then (`VoiceShared::sounded` in `mix_voice`; before, it ramped from the gain
  it was made with), so a cue got ready at normal, then muted, then fired is silent from its
  first buffer (`a_cue_got_ready_before_the_mute_…`). Per voice: before bus and output processing
  (compressor, ducking, limiter), and a cue's reverb tail rings on after a mute. API: `master`, `set_master`/`reset_master` (refused on a
  follower), `masters_follow`, `masters_now`/`masters_away`/`masters_mark`, `masters_moving`
  (the app's `playing`), `display_master(id, source)` (the app's cover). Not the audition's
  engine (its masters stay normal) nor an LTC voice. Tests: `masters_tests.rs` (pure),
  `engine/masters_tests.rs` (real tone on `ManualMix`: -20 dB, mute, back, a cue started muted,
  paused glides, follower refusal, the heartbeat), `app.rs`
  `a_displays_master_dims_its_whole_picture_as_one` (lavapipe).
