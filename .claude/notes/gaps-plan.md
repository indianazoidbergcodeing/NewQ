# Closing the gaps against WATCHOUT, QLab and disguise (from 0.30)

On 2 Dec 2026 the owner asked for the audio and video gaps to be closed (a comparison with WATCHOUT 7,
QLab 5 and disguise; lighting is out of scope), with a release at each major change and no questions
unless one can't be reasoned out. This file holds the order, the rules of each part and what
"complete" means for each release.

## Order

| Release | What | Why this order |
|---|---|---|
| 0.30 | **LTC in and out; a timeline locked to timecode.** Small items: double-GO guard, README's stale alpha line. | Medium work, high value (concerts and corporate shows slave video to LTC). Touches `media/audio.rs` input and output, so it goes before buses. |
| 0.30 or 0.31 (beside LTC) | **Projection: black-level lift, MPCDI import, a finer mesh.** | Separate files (`blend.rs`, `mesh.rs`, `render.rs`, the Displays page). Ships with whichever release is ready. |
| next | **Audio buses and speaker processing**: named buses between cues and device outputs, a matrix per bus, EQ/delay/limiter per output, ducking, more fade curves; files with more than 8 channels. | Large. Rewrites the mix path: starts from LTC's merged result. |
| next | **Live and generated pictures**: sound from NDI and cameras, deinterlace, a shader (WGSL/ISF) cue. | Medium, independent of buses. |
| next | **Object audio**: sources placed in the room and panned over the speakers' positions (the 3D stage's or a 2D map), moved by fades. | Needs buses. |
| later | **10-bit/HDR composite, NotchLC.** (Image sequences are in: `media/sequence.rs`; 16-bit stills and sequences and EXR since 0.38, `areas/media-and-streams.md`.) 16-bit composite, 10-bit decode and HDR output (PQ/HLG) are in (`deep.rs`, "Picture precision" and "HDR output" in `areas/compositor-and-displays.md`); NotchLC is in too (Dec 2026: "NotchLC" in `areas/media-and-streams.md`), tried only with files the tests write. | Large; the composite format ripples widely. |

**HDR output (PQ/HLG), built (Dec 2026), tried only in simulation.** Parked at first with the
16-bit composite (nothing here offers an HDR surface: Xvfb and lavapipe, `Bgra8Unorm: SRGB` only),
then built to be right by its sums: a per-display *Dynamic range: SDR / HDR (PQ) / HDR (HLG)* beside
*Picture precision* (16-bit only) with an *SDR white* level (203 nits, BT.2408); the window choosing
a format and colour space pair from `SurfaceCapabilities::format_capabilities` (`Rgb10a2Unorm`, else
`Rgba16Float`, with `Bt2100Pq` or `Bt2100Hlg`) through `Gpu::configure`, only while the
monitor's system doesn't say it is out of HDR (`display_hdr_info`: Direct3D 12 offers PQ and Metal
PQ and HLG whatever the monitor), falling back to SDR and saying so (log and Displays page) when
the monitor isn't in HDR, none is offered or it is refused; the present pass of `deep.rs` encoding
for the colour space actually configured (sRGB curve to linear, BT.709 to BT.2020, white level, PQ,
or HLG display-referred through the inverse OOTF). Checked against the published PQ and HLG values and, on
lavapipe, drawn into `Rgb10a2Unorm`/`Rgba16Float` textures standing for the surface. Details and
what was chosen: "HDR output" in `areas/compositor-and-displays.md`. Still to do with an HDR
display: try it (Windows' *Use HDR*, a Mac's EDR display, a projector taking HLG), read the
"surface colour spaces" and HDR log lines, check how SDR white looks (on a Mac in particular,
where EDR places it), and that a Mac's headroom reading starts PQ; not done: scRGB
(`ExtendedSrgbLinear`), HDR metadata (wgpu sets none), the note for displays on other computers
of a show network.

**Parked, because nothing here can build or try them:** ASIO (needs the ASIO SDK at build time on
Windows and its licence checked against `LICENSE-*`; it would also change the release build, which the
dry run doesn't build), Spout/Syphon, genlock/framelock (NVAPI and sync boards), DeckLink without
FFmpeg, AU/VST/CLAP hosting. Not shipped inside a release whose other
parts are proven. Revisit with real hardware.

## Second round (from 0.36, after "keep at it; I will test when I can")

The owner will try on real equipment what can't be tried here, so "can't be tried here" alone no
longer parks a feature: it is built, tested against its own sums and simulations, and its release
says plainly what was only simulated. Order:

| Release | What |
|---|---|
| next | **HDR output (PQ/HLG)** per display, on the 16-bit path (`deep.rs`), as described above. |
| next | **Camera auto-alignment**: a camera sees Gray-code patterns each projector throws, and NewQ works out each projector's warp mesh (and the edge blend where two overlap) onto the camera's view of the surface. Simulated in tests by drawing the patterns through a known projector-to-camera mapping. |
| later | Object audio's follow-ups (a place keyframed on a timeline; a clip restarted as a new instance from its own place). (16-bit 3D-stage feeds, deep stills and EXR: built for 0.38, simulated only.) |

Still parked: ASIO (its SDK is GPLv3 or a signed Steinberg licence, and NewQ is MIT/Apache: the
owner's call), Spout/Syphon (NDI in and out, and screen capture, cover sharing pictures with other
programs), genlock/framelock and DeckLink without FFmpeg (need sync boards and SDKs), plug-in
hosting (VST/AU/CLAP: large, and a crashing plug-in in the show's sound path is a risk of its own).

## LTC rules

- **LTC in**: decoded from a channel of an audio input device (the live-audio input path), every
  frame rate (24, 25, 29.97 drop and non-drop, 30), either polarity, speed within ±10% (varispeed
  tape). The decoder is pure and tested with synthesised samples (made by the encoder, with noise and
  level changes), no device.
- **LTC out**: a Timecode cue can send LTC on an audio output channel instead of (or as well as)
  MTC, sample-generated, the same start/rate/drop choices as its MTC.
- **Triggers** (the existing MTC triggers) read whichever source is chosen: MTC, LTC, or either.
- **A timeline locked to timecode** ("Follows timecode"): its clock is the incoming code plus an
  offset. When the code stops it freewheels for a set time (default 2 s) and then stops (or carries
  on, a choice); when it jumps it jumps; small drift is followed smoothly, as the network's clock
  follows (no picture jumps for jitter).
- **Show network (R21)**: the primary reads the timecode and its timeline runs as any timeline does;
  followers follow the primary as for any timeline, never reading timecode themselves. A follower
  that has its own timecode input ignores it (said in words).
- Tested on a test-owned clock (`Engine::tick_shared`), never the wall clock.

## Projection rules

- **Black-level lift**: per display, in the overlap's complement, a raised floor so the blend's grey
  bands in dark scenes are matched; the width and level from the edge blend's own settings, plus a
  level per display. Off by default; off is byte for byte as before.
- **MPCDI** (v2, the warp-and-blend profiles VIOSO, Scalable and others write): imported as a file
  reference, never stored in the show (the show is serialised every frame). The file is read on a
  thread through `locate`, kept by key, in the manifest (travels to the other computers), known to the
  Media manager (missing, relink, collect), and an import in flight is tied to the show it started in.
  Its warp (per-pixel lookup) and blend (alpha, black level if present) replace the display's own
  corner pin, mesh and blend while it is on; switching it off gives them back.
- **Finer mesh**: beyond 9x9 (up to 33x33), old shows unchanged.

## Complete, for each release

- an end-to-end test of what is new, and a test that shows not using it play exactly as before (the
  same samples on the fake device; the same pixels from the compositor);
- a Fable review of the release's diff, with its findings fixed;
- a headless run of the app with screenshots where the UI changed;
- `scripts/check.sh full`, alone, and CI green on all three systems;
- CHANGELOG ("tried only in simulation" where it is), README, area notes.

## Agents

Two feature agents at a time, so a slot stays free for review and fixes. Agents share
`CARGO_TARGET_DIR` but each sets its own `CARGO_BUILD_BUILD_DIR` (`target/build-<name>`): with cargo
1.100 two agents otherwise write the same test binary whatever their codegen units, and one runs the
other's ("0 tests"). Each worktree links `test_media` from the main checkout before its first check.
A fix commit that adds a new mechanism (not only a correction) gets a second review read.

## Second round

- **Camera alignment (2D), built Dec 2026** (`src/align/`, `areas/compositor-and-displays.md`
  "Camera alignment"): one camera, Gray-code structured light, a mesh and a blend map per
  projector, Apply as one undo step. Tried only in simulation; a real camera and projectors are
  what is left (auto exposure, rolling shutter, a camera's own lens distortion: none modelled).
  **3D (projector poses from a camera), built Dec 2026** (`src/align/place.rs`, `sim3d.rs`,
  `ui/align_place.rs`; `areas/compositor-and-displays.md` "Camera alignment, 3D"): the camera
  solved as a projector from stage corners matched on its still, camera rays onto the screens,
  each projector solved by `calib` from hundreds of points with a trimmed refit, Apply as one
  undo step. Tried only in simulation; pinhole camera (no lens distortion).

## Third round (from 0.41, 6 Dec 2026)

The owner: "make this the world's best, most beautiful and most intuitive display software", the
best of WATCHOUT, disguise and QLab, audio and video only (lighting only as control cues to
consoles, which OSC/MIDI/MSC out already cover). Release after each major feature, few questions.

What a look at the app showed (headless, demo show, both interfaces): text cut off with no ellipsis
(target column, Cont., the status bar, the inspector's last row); the new interface's Editor has no
picture; the inspector is one long form; a playing cue shows only a countdown, no fill, no
thumbnails or waveforms; monospace debug-style words in the preview header; a progress bar's text
under its own playhead. The feature comparison (QLab 5.6, WATCHOUT 7.9, disguise r32) ranked:
audition; installed fonts and rich text; playlist/random groups; cue values set from OSC/MIDI;
QLab-compatible OSC replies for Companion/Stream Deck; drag/scale/crop on the preview with snapping;
cue templates and Paste Properties; blend modes; masks; content variants (cue sets/indirections);
then collaboration, audio slices and envelopes, override controls, speed fades and paths, device
library, wipes, automatic failover, snapshots, played colours/flags, LUTs, scheduler, nested
compositions, watched media folders, PosiStageNet, HTML layer.

| Release | What |
|---|---|
| 0.41 (released 6 Dec) | **Look and feel**: one theme (type scale, spacing, colours), ellipsis with the whole text on hover everywhere, a status bar of chips, cue rows with a progress fill, thumbnails and waveforms; the new interface's Editor shows the picture. |
| 0.42 (released 7 Dec) | **Audition**: play a cue or the standing-by sequence to an audition audio output and an audition preview, never to the house; MIDI/OSC/timecode sends held back. |
| 0.45 (released 10 Dec) | **Inspector in tabs** (Basics, Triggers, Time & loops, Levels, Geometry, Effects), cue templates and Paste Properties. |
| 0.43 (released 7 Dec) | **Two-way OSC** (QLab-compatible replies and updates) and **cue values from outside** (OSC/MIDI faders to level, opacity, position). |
| 0.44.1 (released 10 Dec; 0.44.0's Windows package failed, never published) | **Drag, scale and crop on the preview**, snapping, Shift/Ctrl, zoom to pointer, Frame All. |
| 0.46 (released 10 Dec) | **Group modes**: Start first and enter, Start one at random (no repeat), Play in order with Loop and Shuffle; same pick on every computer. |
| 0.47 (released 10 Dec) | **Fonts and styled text**: installed fonts or a show's font file (travels as media), styled words, outline, spacing and a box. |
| 0.48 (released 10 Dec) | **Blend modes and masks**: nine blend modes, shape masks with a soft edge, mask pictures, track mattes. |
| 0.49 (released 11 Dec) | **Content variants**: named sets of choices (Language: English, French), a file or words per choice on a cue, switched from the top bar, a Set variant control cue, OSC and the web remote; a playing cue keeps what it started with (`show-and-engine.md`, "Content variants"). Tried on one computer and in `World` only. |
| 0.50 (released 12 Dec) | **Audio slices and level envelopes**: slice markers on a sound or video cue's waveform (once, counted, or vamp until devamped), devamp at the end of the pass worked out at its due shared time on every computer, a drawn level envelope, the waveform editor, QLab 5's slice OSC keys (`network.md`, `media-and-streams.md`). Four rounds of review. Tried with the simulated sound card and real FFmpeg decoding only; not on a show's own sound card, nor with Hap, keyframed speed or timeline run-outs on real hardware. |
| 0.51 (released 14 Dec) | **Automatic takeover** (optional, off by default; Settings ▸ Show network; holds back while a display hears the primary, a hearer went quiet with it, it hears nobody, or the primary said it leaves; three review rounds) and **played marks and flagged cues** (Ctrl+Shift+F, Ctrl+G, QLab `/cue/x/flagged`; remote arm and flag work in Show mode). Simulated (`World`, loopback sockets) only; never on separate computers. |
| later | the rest of the ranked list: collaboration, override controls, speed fades and paths, device library, wipes, snapshots, LUTs, scheduler, nested compositions, watched media folders, PosiStageNet, HTML layer. |

Paused after 0.43 at the owner's word (7 Dec). Next, in order: the inspector in tabs with cue
templates and Paste Properties; drag, scale and crop on the preview; then the "later" row. Left
from the round: the inspector's cut-off last row (the tabs should end it); thumbnails aren't remade
when a file changes on disk; the Operator view, Settings and Show mode not yet looked at in the new
theme; `/cue/x/preview` for Audition over OSC (a TODO in `qlab.rs`). Each review round here found
real faults; three rounds was usual for anything touching the show network or the house's sound.
