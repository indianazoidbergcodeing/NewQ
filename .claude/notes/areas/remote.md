# Remote control, sends and feedback

Covers `src/remote.rs`, `src/feedback.rs`, `src/timecode.rs`, `src/output.rs`, `src/projector.rs` (PJLink), `src/clock.rs`, `src/web.rs`, `src/web_page.html`, `src/clicker.rs`.

Moved word for word from the Layout section of `CLAUDE.md` (commit 2589061). Read this before
working in these files, and keep it true when the code changes. A heading that says "Part of"
is a piece of a longer entry that covered several areas.

- `src/feedback.rs`: OSC feedback to the address in `RemoteSettings::osc_feedback`
  (`snapshot`/`changes`/`repeat` are pure and tested; `Feedback` paces and sends). Timelines:
  `timelines_to_tell` (every timeline list, plus `Engine::timelines`: runs not stopped or still fading),
  `state_word`/`state_text` (the web remote uses them too), `/newq/go` from `go_text` (`GoPlan::describe`).
- `timecode::Generator` makes MTC messages; `output::MtcRunner` is its paced thread
  (`ActiveKind::Timecode`, dropped to stop). Send cues' `Program` target runs only
  when `Prefs::allow_scripts` (per computer; `output::set_scripts_allowed`).

- `src/qlab.rs` (with `qlab/server.rs`, `qlab/run.rs`, `qlab/tests.rs`): two-way OSC in QLab's
  shape for Companion/Stream Deck. Pure: `messages`/`osc_args` (every argument), `ask` (an
  address to an `Ask`: `Do(Command)` from `remote::osc_command` for actions, `Get`/`Values`/
  `Children`/`PlayheadId` queries, `Set` values from outside with `/+` `/-`, the session's
  `Updates`/`Thump`/`Connect`/`AlwaysReply`, `Setting` for the workspace settings Companion polls),
  `answer` (queries to JSON from a `World`), `reply` (`/reply<address>` + QLab's JSON),
  `Clients` (only clients with state, `ask_for`: updates or alwaysReply; bounded `MAX_CLIENTS`,
  the oldest UDP one makes room, an open TCP one never; UDP forgotten after `SILENCE` 61 s by a
  passed-in `now`, TCP kept while open), `watch`/`updates` (playbackPosition per list, cue_id per
  changed cue (its JSON hash, taken again only when the show changed: `json_stale`/`json_at`, and
  running/paused), cue_id L<list> when a list's cues change, the workspace alone past
  `MANY_CHANGED`, dashboard), SLIP `slip`/`Unslip`. Ids: a cue's is its `CueId`, a list's
  `L<id>`, the workspace's `workspace_id(show_epoch)` (with a per-run random: a save or Save As
  keeps it; the updates start afresh when it changes). Types and colours map to names Companion's
  module keeps (`type_name`, `color_name`); `/version` says `5 (NewQ x)` (the module
  `parseInt`s it: QLab 5); `/connect` says `ok:` (the module's test; QLab's docs say `ok`);
  replies go to the UDP source port, where the module listens (53001), and `udpReplyPort` says
  that port; playbackPosition with no playhead has no argument (the module reads `none`).
  Checked against companion-module-figure53-qlab-advance's `qlabfb.js`. `mode` is a group's QLab
  5 number (`GroupMode::qlab_number`: 1 enter, 3 timeline, 4 random, 6 playlist; 0 otherwise);
  `playlistLoop`/`playlistShuffle` and `/cue/x/playlist/doLoop|doShuffle` read a playlist's
  ticks (QLab 5's OSC dictionary; not settable here). `server.rs`: `OscServer`
  (UDP + TCP on the same port, or any port with port 0 when that one is taken; an `Inbox` of
  `INBOX` messages, `try_send`, `dropped` counted into `RemoteStatus::osc_dropped`; `PER_PASS`
  taken a pass; `MAX_CONNECTIONS` 16, ids from a static counter, a writer queue bounded at
  `QUEUED_BYTES`, full: closed; a connection silent `IDLE` 5 min not `keep`-ed (updates) closed);
  `Event::{Message, Closed}` to `Remote::drain_osc`, replies by `Remote::send_osc`. `run.rs`:
  `Qlab::run` (`coalesce`: the last absolute set per client, cue and value in a pass) and
  `handle` (on the main thread, `App::run_osc`; actions through `ui::run_remote`, logged at info,
  queries at debug, sets at trace; queries always answered, actions and sets only after
  `/alwaysReply 1`, as QLab) and `Qlab::tick` (updates every `UPDATE_EVERY`). A follower listens
  to nothing (R8), as before. `/cue/x/preview` waits for Audition (TODO in the tests).
- `src/outside.rs` (tests `outside/tests.rs`): cue values from outside (`show::faders::ValueTarget`:
  level dB, opacity, x, y, scale). `set` changes the stored cue (an edit: `History` folds a burst)
  unless `may_edit` is false (Show mode, a test's copy: `qlab::run::may_edit`), and calls
  `Engine::set_from_outside`: `engine/outside.rs` `put` per instance: under a ramp (fade-in,
  fade cue) the ramp is retargeted (from where it is, in the time it had left: it ends where the
  fader is); after a fade cue (faded, or `live_transform`) the fade's own value moves; fading
  out: nothing, and `set` answers an error (as for a cue not playing in Show mode); else a
  `Glides` glide, `GLIDE` 50 ms, applied in the tick where level, opacity and geometry are copied
  from the cue; one that `keep`s (stored unchanged) holds until the instance ends. A fade cue
  `let_go`s what it takes (after reading where the picture is, outside values included). Paused:
  glides wait. Network (`network.md`): `told` (kept ones until the instance ends; the rest at
  least `LINGER` 1 s and until `outside_delivered(true)`: every follower has the edited show) goes
  in `Msg::PlayOutside` (`Leader::outside`, at most 30 a second) and in each heartbeat; an instance
  is named by its anchor (`told_instance`, `SAME_INSTANCE` 0.1 s), fading ones included, so the
  same instance is meant on both sides whichever are fading out; a follower takes them only when
  not behind or ahead, never a list older than the last taken (`Follower::outside_at`; a new
  epoch forgets both it and a kept message), matches a paused instance's anchor moved on by the
  time since it was told, holds each until the primary stops telling it and (not held) its show
  says it, or `MISSED_FOR` 2 s of shared time, and never lets one go on an instance fading out;
  `outside_mark` is 0 with nothing told, so a primary that never sets one sends none;
  `set_from_outside` does nothing on a follower. A failed set is said once per cue and value until
  one works (`outside::Said`, `UiState::outside_said`; forgotten with another show, at most
  `MOST_SAID` 256), for OSC and MIDI alike. `qlab::run::coalesce`
  keeps the last absolute set per client, cue and value within a run of sets (a number by the cue
  it names; `selected`, `playhead`, `active` by the word, never as a number's cue); any other
  message ends a run. MIDI: `Command::Fader` (any
  channel's CC, before the channel filter) -> `outside::midi_command` (learn via
  `UiState::fader_learn` = (index, `show_epoch`), valid only by `outside::learning`: MIDI
  settings open, same show, `may_edit`; else the show's `RemoteSettings::midi_faders`, a blank
  cue skipped, `MidiFader::value_at` interpolates its range either way). Settings:
  `settings::COMPANION`, `settings::FADERS`. Tests: `outside/tests.rs`, `qlab/tests.rs`,
  `qlab/server.rs`, `net/play_tests.rs` (`a_value_from_outside_reaches_the_followers_and_a_late_joiner`
  on the World's clock). Only tried with loopback sockets and simulated engines: no real
  Companion or MIDI controller.

- `src/clicker.rs`: presenter remote. `decide` is the pure GO/Back logic (Back pauses, Back again
  fades out and stops, GO resumes; `BACK_GUARD` ignores a double press); `Shared` is the learned keys
  and learning flow; a Windows low-level keyboard hook and a Mac `CGEventTap` (Input Monitoring) feed
  it with `Command::Clicker`, the in-window `KeyboardInput` is the fallback. Keys are per computer in
  `Prefs`. Not tried on a real Mac or Windows machine. **Switched off** (`clicker::AVAILABLE`): it
  started the global capture at every launch (a Mac would ask for Input Monitoring) and can't tell the
  remote from the laptop keyboard; see `.claude/notes/next-ideas.md` for the device-aware plan.

- `src/remote.rs`: OSC and MIDI. Timelines: `/timeline/<name>/<verb>[/<place>]` parses to
  `Command::Timeline { timeline, does: TimelineDo }` (`timeline_command`, shared with the web
  remote's paths; a place is `Place::Time`/`Marker`, from the first argument, `OscValue`, or a fourth
  part); `run_timeline` (called by `ui::run_remote`) finds it (`find_timeline`: a reference `list:<n>`/`#<id>`/
  `cue_id:<id>` first, then of `timelines_named` a list (first tab) before a group (worked list, main,
  any); a shared name is said in the status bar; feedback's `timeline_address` falls back to the
  reference where a name isn't one timeline's alone) and calls the engine
  (`timeline_go_one`, `timeline_continue`, `timeline_leave`, `timeline_run_from`, `timeline_seek`, a
  stop with `TIMELINE_STOP_FADE`). `remote::fixtures` is a timeline show for tests (here, feedback,
  web, ui). `src/text.rs`: text cue rendering (fonts and spans: `show-and-engine.md`, "Fonts and rich text").

## Part of the `src/remote.rs` entry (a run of other files' notes): timecode, sends, PJLink

  `src/timecode.rs`: MIDI Time Code decoding and the trigger follower; drop-frame counting
  (`Timecode::count`/`from_count`/`seconds`, `Rate::drops`); `Source` (Mtc/Ltc) and `Incoming`,
  the code followed: with both followed (`RemoteSettings::mtc`/`ltc`, *Settings ▸ MIDI ▸ Timecode*,
  `settings::TIMECODE`) the one heard first is kept until silent `SOURCE_SILENCE` (0.5 s);
  `Engine::on_code(source, …)` (`on_code_late` with an age) is the one way in for MTC
  (`on_timecode`) and LTC (`Command::Ltc`, which carries how long ago its frame ended by the input's
  samples), so triggers, the status line and timelines that follow timecode (`timeline.md`) read the
  same code; a code heard since the last tick is charged no age (`Incoming::fresh`: each frame is a
  lower bound on the code, and the follow takes their most; half a tick, as it was, ran ahead).
  MTC at 29.97 is non-drop unless `RemoteSettings::mtc_drop` (*MTC at 29.97 is drop frame*,
  `settings::MTC_DROP`, unwritten when off), matching the timecode cue's default; drop frame
  recounts the quarter frames' two-on as drop frame does.
  `src/ltc.rs` (with `ltc/tests.rs`): LTC, pure. `Encoder` (biphase mark, transitions placed
  sub-sample, a `Generate` for the audio thread) and `Decoder` (any sample rate, either polarity,
  level changes, noise, ±10% speed, dropouts, jumps; 29.97 non-drop and 30 told apart by frame
  length; a frame read is reported as the frame now starting). What it hands on is checked:
  nothing until the rate is known (two frame lengths in a row agree; for 30 counted, the mean of
  `THIRTY_LENGTHS` 8 says 29.97 or 30, then sticky: flips after `FLIP_AFTER` 12 frames past
  29.976/29.994); an odd count of ones is a misread unless the source doesn't keep the polarity bit
  (4 of the last 16 odd: `PARITY_OFF_AFTER`); a frame not where the clock is by the time since the
  last taken (`on_from`, up to `MOST_ON` 30 frames on) waits for the next to confirm it; the
  count a second only from confirmed wraps, 24/25/30; frames further apart than a dropout
  (`MOST_ON` + 1 lengths) forget what was learnt (`forget`), so a new source is learnt afresh. Tests synthesise samples at
  44.1/48/96 kHz with the encoder, and modulate hand-spoiled frames (`spoiled_take`). LTC in is `media/ltc_in.rs` (`media-and-streams.md`); LTC out is
  the timecode cue's `TimecodeSends` (`Mtc`/`Ltc`/`Both`, lenient: any other value is `Mtc`),
  `ltc_output`, `ltc_channel`, `ltc_db` (`LTC_DB` -12), `drop_frame`: `Engine::start_ltc` spawns a
  generated voice (`AudioOut::spawn_generated_voice`), paused and let go with the show; the
  round trip through the fake device and the decoder is
  `engine::tests::a_timecode_cue_sends_ltc_on_its_channel_at_its_rate_and_pause_holds_it`. Its
  voice's device lost: said once and let go (the `ActiveKind::Timecode` arm), not reopened, as
  for audio cues. A made voice's queue is at least a second of its device (`GENERATED_QUEUE`);
  dead voices are freed off the audio thread by `mix_each`'s janitor like any other. The
  inspector's LTC rows and *Follows timecode* are driven by the mouse in `ui/follow_timecode_tests.rs`
  (1280×760, both interfaces). Only tried in simulation: no real LTC source, desk or recorder.
  `src/output.rs`: send cues' OSC and MIDI messages and the sender thread.
  `src/projector.rs`: PJLink (commands, MD5 digest, the conversation; tested
  against a fake projector on loopback). Projector and TCP sends run on a
  thread per host from `output.rs`.

  **No OSC or MIDI send waits on a name lookup** (R2 of the 2026-11-26 review). The
  `send-cues` thread sends MIDI and OSC/UDP to a literal address (`literal_ip`) itself,
  with no lookup. OSC and UDP (`NetworkOut` without TCP is an `Outgoing::Osc` too) to a
  host *name* go to a thread for that name (`start_name_sender`, keyed by the lowercased
  name, so every port of it keeps one order). While its first lookup runs, that name's
  messages queue (`NAME_QUEUE` = 64; past that one is not sent, with an error); a message
  that waited over `NAME_HOLD` (3 s) is not sent and says so, since a GO seconds late is
  worse than one the operator is told was lost. A failed lookup fails what waited for it
  in one error, and the next message looks again. A found address lasts `NAME_FRESH`
  (30 s), then is looked up again in the background while messages go to the one known (a
  failed refresh keeps it). Errors reach the status bar and log through `Outbox::errors`
  → `Engine::problem`. Lookups go through a `Resolver` (`system_resolver`, or a stand-in
  in tests that a test holds shut). Order between a name and an address for the same
  machine is not kept: they are two queues.

  `Feedback` (`feedback.rs`) uses an address as it is and looks a name up on a thread; the
  slot carries a generation number so a slow, older lookup can't overwrite a newer
  setting (R14 of the Fable review).

## Part of the `src/remote.rs` entry (a run of other files' notes): time-of-day triggers

  `src/clock.rs`: time-of-day triggers (local time via `jiff`).

## Part of the `src/remote.rs` entry (a run of other files' notes): the web remote

  `src/web.rs` and `web_page.html`: the web remote (HTTP on plain `std`
  sockets, handlers tested as functions and over loopback). `/api/timeline/<ref>/<verb>[/<place>]`
  (`timeline_command_for`) and the state's `timelines` (`timelines_json`: ref, state, clock, length,
  next pause, markers), drawn as a card each by the page's `renderTimelines`.

## Audition: nothing is sent

  `Outbox::dry()` (no thread, `start_timecode` makes no clock) is the audition engine's; its
  send and timecode cues say what they would have sent (`Engine::take_would_send`, words from
  `output::describe`), shown in the Audition window. `Engine::record_sends` (tests) swaps in a
  recording outbox so `net_sent` proves nothing reached it.

- Content variants (Dec 2026): `remote::Command::Variant { set, choice }` from OSC
  `/newq/variant/<set> <choice>` (text, or a whole number ≥ 1 for the place in the list) or
  `/newq/variant/<set>/<choice>`, and the web remote's `POST /api/variant/<set>/<choice>`;
  `ui::run_remote` finds both (`#n` a place, else a name, else a plain number a place; OSC's
  whole-number argument is sent on as `#n`; the web page sends `#n`) and calls
  `variants_ui::switch`, else logs. `qlab::ask` hands `/newq/variant` to `osc_command` (tested
  from the bytes). `web::snapshot_json` adds `variants` ([{name, choices,
  in_use}]) only when the show has sets; `web_page.html` draws a row of buttons per set.
## QLab slice keys (Dec 2026)

  `qlab.rs`: `sliceMarkers`, `sliceMarker/{i}` (also with the index as argument, `/time`,
  `/playCount`), `lastSlicePlayCount`, `lastSliceInfiniteLoop` answered (infinite = -1, the last
  slice is the cue's Loop); sets and add/delete are `Ask::Bad` (read only). Test
  `qlab/tests.rs::slice_markers_are_answered_as_qlab_5_gives_them_and_not_set`.

## QLab flag keys (Dec 2026)

  `qlab.rs`: `flagged` answers `Cue::flagged`; `/cue/x/flagged <bool>` (QLab 5's booleans,
  `qlab_bool`: a number is true unless 0, a word by its first letter N/F/0 or Y/T/1-9, `toggle`)
  and `/cue/x/flagged/toggle` are `Ask::Do(Command::Flag(cue, Option<bool>))`, done, with
  `/cue/x/arm|disarm|armed`, by `ui::remote_edit` (owner's ruling: in Show mode too, as QLab lets
  a remote arm and a stage manager flags during a run; never under `test_locked`; no such cue or a
  test's show is an `Err`, which `qlab::run` answers with `status: error` to an `/alwaysReply`
  client; `run_remote` logs it). `remote_step` makes the change its own undo step (the
  operator's burst closed before, its own after) and sets `json_stale`. `isChildFlagged`
  (in `CUE_KEYS`) for a group and for a list (`#L<n>`); other cues have none. The change reaches
  subscribed clients as any cue edit does (its JSON hash). QLab 5 has no played-state key
  (no `hasPlayed`/`hasFired` in its dictionary), so none is answered. Test
  `qlab/tests.rs::a_cues_flag_is_read_and_set_as_qlab_5_does_and_told_to_who_asks`,
  `a_flag_from_outside_is_a_step_of_its_own_beside_the_operators_edit`.

- Override masters (Dec 2026): OSC `/newq/master/sound|picture[/mute|black|reset]` and
  `/newq/master/output|display/<n>[/…]` (`remote::master_command`; no verb: the level from the
  argument; `mute`/`black` 1 or 0, none turns it over; `/mute` only for sound, `/black` only for
  picture) → `Command::Master { which: MasterRef, does: MasterDo }` → `ui::run_remote` →
  `overrides::remote` (`masters::find`: place from 1 first, else the name as written, trimmed,
  then `_` for a space; a follower and `test_locked` refuse; a level is clamped to ±1000 before
  it is made an f32). `qlab::ask` falls through to it. MIDI: `MidiFader::master` (`sound`,
  `picture`, `output/<name>`, `display/<name>`; `MasterRef::parse`/`text`; serde default,
  unwritten when empty: an older NewQ reads a fader with no cue, which moves nothing) is handled
  in `outside::midi_cc_with` (`masters` false under `test_locked`) before the blank-cue skip;
  `MasterRef::parse` keeps the name's own spaces: `value_at` (the fader's target set to Level or
  Opacity by the MIDI page's *Moves* combo) to `Engine::set_master`; a master the show lacks is
  said once (`Said::missing`). Tests: `ui/overrides_tests.rs`
  `osc_moves_each_master_by_place_or_name`, `outside/tests.rs`
  `a_midi_fader_can_move_an_override_master_and_never_the_show`. Not tried with a real controller.
