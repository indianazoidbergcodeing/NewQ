<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/newq-logo-dark.svg">
    <img alt="NewQ" src="assets/logo/newq-logo.svg" width="380">
  </picture>
</p>

NewQ is a free, cross-platform show playback and control system for theatre and
live events. The same program runs a slideshow from one laptop, or a rig of
networked computers playing video, sound and live cameras to projectors and LED
walls across a venue. It gathers the best ideas from years of show software into
one program, and adds the ones nobody else ships.

- **Small shows:** drop in pictures, films, sound, a PowerPoint or a PDF, and
  press GO. A presenter remote, a speaker timer and a clock are built in.
- **Theatre:** cue lists with fades and crossfades, layers, sound matrix routing
  and effects, show and edit modes, OSC, MIDI, MIDI Show Control and timecode in
  and out, projector control and a web remote for a phone.
- **Large rooms:** timelines, many displays with edge blending and mesh warp,
  cameras and capture cards, NDI, and streaming or recording any display. A show
  network keeps several computers in step on one clock, measured within a frame
  of each other, with a backup that can take control.
- **Planning:** a 3D view of the venue (a model of your own, or one of the
  samples) with the screens placed in it, showing what each display will look
  like in the room.
- **Before the show:** Test Mode checks that this computer, its displays and
  the network can play the show, and writes a report you can send.

It's built in Rust on [FFmpeg](https://ffmpeg.org), [wgpu](https://wgpu.rs) and
[egui](https://github.com/emilk/egui).

## Download

Pre-built binaries for Windows, Linux and macOS are on the
[Releases page](https://github.com/r2a42/NewQ/releases). Every download
includes FFmpeg and the MediaMTX streaming server, so there's nothing else to
install.

## Code signing policy

- **macOS:** the app is signed with an Apple Developer ID and notarised by Apple.
- **Windows:** the download is not code-signed yet, so SmartScreen warns the
  first time (see *Windows "protected your PC" warning* below). We have applied
  to [SignPath Foundation](https://signpath.org) for free code signing for
  open source projects; this section will name them once a certificate is issued.
- **What is signed:** `newq.exe` and the Mac app, which are built from this
  repository's source. The third-party programs bundled in the download (FFmpeg
  and MediaMTX) are separate open source programs; on Windows and Linux they are not signed by us, and in the Mac app they are
  signed with the app's Developer ID because macOS requires every program
  inside a notarised app to be.
- **How:** every release is built by the GitHub Actions workflow in
  [`.github/workflows/release.yml`](.github/workflows/release.yml) from a tagged
  commit; nothing is signed on anyone's own computer, and a Windows signature
  will need a manual approval for each release.
- **Team roles:** NewQ has one maintainer, Sean McNally
  ([@r2a42](https://github.com/r2a42)), who is its author, reviewer (of any
  change from someone else) and approver of signing requests. The accounts used
  for signing and for the repository use multi-factor authentication.

## Privacy

This program will not transfer any information to other networked systems
unless specifically requested by the user. NewQ has no telemetry and no update
check. It uses the network only for what you set up: OSC, MIDI-over-network,
the web remote, NDI, PJLink and TCP sends, and streams go to the addresses you
enter, a computer switched on to be part of a show network announces itself on
the local network and talks to the other NewQs there, and *Test Mode* downloads its free test media when you start a test with that box ticked. The zip a test makes
stays on the computer until you send it yourself.

## Features

- **NDI video in and out:** with the NDI Runtime (from ndi.video; NewQ can't
  ship it) installed, *NDI sources on the network appear in a camera cue's list*
  as *NDI · name* and play like a camera, scaled to the mode set on the cue. A
  display's *Send out* section has *NDI source*: give it a name and other
  computers see it as an NDI source of that picture. A camera cue on an NDI
  source can play its sound too (*Play its sound*, below); what NewQ sends out
  is picture only.
  NewQ talks to NDI in a separate helper process, so a fault in NDI's library
  can't stop the show. SMPTE ST 2110 isn't supported: it needs PTP timing and
  packet pacing that a program can't do through a normal network card; use a
  2110 gateway fed from a display output or NDI.
- **Dante audio:** NewQ reaches a Dante network through an audio device: Dante
  Virtual Soundcard on this computer, or an interface with Dante built in. It
  shows in an audio output's device list marked *(Dante)*, with all its channels
  (up to 64) to route cues to; subscribe the channels in Dante Controller.
  Nothing else is needed or possible: Dante has no interface for a program to
  join the network by itself.
- **Colour labels, find, lock and renumber:** label a cue with a colour (right-click
  it ▸ *Colour*, or the swatches in the inspector) and it gets a stripe and a
  faint wash in the list. The *Find* box over the list (**Ctrl+F**) shows only
  the cues that match what you type, by number, name, notes, type (say
  "video"), file name or colour; a group stays with the matching child inside
  it, and **Esc** clears the box (and isn't Panic while you're typing in it).
  *Edit ▸ Renumber cues* numbers them 1, 2, 3 down the list (a group's
  children 3.1, 3.2), and can be undone. **Played marks and flags (rehearsals):** a cue
  that has played since the show was opened has its number dimmed and a small
  tick beside it, in both interfaces, so you can see how far a run got;
  *Cue ▸ Clear played marks* starts afresh (they are never saved, and a
  test's cues leave none; on a show network the primary's clear counts on every
  computer). Flag a cue to come back to it (right-click ▸ *Flag*, the
  *Flagged* tick on the inspector's *Basics* tab, or **Ctrl+Shift+F**) and it
  gets an amber flag at the end of its name. Flags are saved in the show (a cue
  not flagged writes nothing, so older shows load as they were). **Ctrl+G**
  (*Cue ▸ Next flagged cue*) selects the next one and puts the playhead on it,
  going round (a group folded over it opens); the *Flagged*
  button by *Find* (or typing "flagged") shows only those; *Cue ▸ Clear all
  flags* takes them all off as one step to undo. QLab's `/cue/<n>/flagged`
  reads and sets a flag over OSC (`1`/`0`, yes/no, `toggle`), and
  `isChildFlagged` says whether a group has a flagged cue. Flagging and arming
  from a remote work in Show mode too (they run the show; each is a step of its
  own to undo); in the window, flagging is an edit, refused in Show mode as
  arming is. On a show network a follower's *Clear played marks* is greyed:
  the primary's clears them everywhere. **Show mode and edit mode:** the **EDIT MODE / SHOW MODE** button at the top
  right (or *Edit ▸ Show mode*, **Ctrl+Shift+L**) switches between them. In show
  mode nothing in the show can be changed by accident: the inspector, settings,
  the list's editing commands, arming, dropping files, New and Open are all
  refused, and a cue's right-click menu is only Fire, Audition, Fade out and Stop; GO, stop,
  pause, the cart, hotkeys, OSC, MIDI and the web remote work as always. Leaving
  show mode asks first. The mode is remembered for this computer, so a restart
  in the middle of a show comes back in show mode; it isn't saved in the show.
- **Overrides: master faders for the whole show.** *Window ▸ Overrides* (or **Ctrl+Shift+O**,
  Cmd+Shift+O on a Mac) opens a fader for all the sound and one for each audio output (in dB,
  from silence to +10 dB, each with **Mute**), and a fader for all the picture and one for each
  display (its brightness, each with **Black** to take that display to black). They work on top
  of every cue, as WATCHOUT's and disguise's masters and QLab's overrides do: a cue's own levels,
  fades and the show are never changed, nothing is marked unsaved and there is nothing to undo,
  and they work in Show mode. Every change glides there over a quarter of a second, so nothing
  jumps; double-click a fader, or press its **↺**, to put it back to normal. **While any of them
  is not at normal, the status bar says so** in a chip that is always shown ("Overrides: Sound
  -12.0 dB"; red for a mute or black), so the sound pulled down at the interval is never
  forgotten. In the classic interface the Overrides is a pane like the others (dock it, or pop
  it out into a window of its own); in the new interface it runs down the right of the
  Operator view, or in a window of its own. They are kept for the run, not saved with the show:
  **a show opened (or a new one) starts with every master at normal**, so a level set for one
  evening never comes back the next; where the panel is in the window is kept with the layout.
  A display's master darkens its whole picture as one (what is under a picture never shows
  through), what its stream sends and the 3D stage's screens showing it too; a sub display
  takes its own master and that of the display it is part of. A mapped projector's display, or
  one showing the 3D stage, is made of other displays' pictures, already darkened by theirs:
  the picture master counts once there, and its own master on top (its stream too). Its test
  pattern and frame rate, a line-up's crosses, camera alignment's patterns and a display
  computer's card are never darkened, so a projector can be lined up during a blackout. (The
  3D stage's room itself, outside its screens, is not darkened by *All picture*.) The sound masters
  turn down each cue's own sound on its audio output (a cue on a bus by the bus's output), so
  they come before the buses' and outputs' EQ, compressors, ducking, delay and limiter, and a
  reverb or echo on a cue still rings out after a mute; LTC timecode and an audition are never
  touched. Test Mode runs with the masters as they are (put them back first to measure at
  full); a master of a display that Test Mode's own show hasn't got waits and acts again
  afterwards. On a show network the primary's masters apply on every computer, each display
  computer to its own displays and each audio output where it plays; each computer glides by
  its own clock, a computer that joins late has them too, and a backup's Overrides (Ctrl+Shift+O
  opens it there too) shows the primary's, greyed. OSC `/newq/master/…` and MIDI faders move them too (see Remote control).
- **Audition: preview a cue while the show plays or the house is in.** Right-click a
  cue ▸ *Audition*, press the 🎧 *Audition* button in its inspector, or press
  **Ctrl+Shift+A** (Cmd+Shift+A on a Mac) to play the selected cue on this computer alone:
  its sound on the *audition audio output* and its picture in the *Audition* window
  (*Window ▸ Audition*, which opens by itself). Nothing of it reaches the house: no
  display, no house audio output, no MIDI, OSC, MSC or timecode to other gear, and
  nothing to the other computers of a show network, on a primary or a follower alike.
  The window lists what is auditioning, each with *Stop*, and *Stop all*;
  *Audition from here* plays the cue standing by and the cues it continues into
  (auto-continue and auto-follow), without moving the playhead. It works in Show
  mode, since that is when it is wanted.
  - *Settings ▸ This computer ▸ Audition* chooses the audio output (a device and
    its first channel, a pair or one channel; usually headphones). Every channel a
    cue plays on is folded onto those: the show's odd channels on the left, its even
    ones on the right, so a cue routed to channels 7 and 8 of the house interface is
    still heard. The house's EQ, delays, limiter and room speakers are the room's and
    aren't applied; a cue's own fades, levels, effects and its bus are. With none
    chosen an audition still plays its picture, and the window says the sound is
    silent and why (as it does when the channels are past the device's). The same
    device as a house output is fine on channels the house doesn't play on
    (headphones on 3–4 of a four-out interface); on channels the show's cues, buses,
    speakers or LTC use there (armed cues only), nothing is auditioned and the window
    and the settings say so in red; an audition playing when a house cue is routed onto
    its channels is stopped, and says why. One card is known by the name the devices
    opened call themselves (the system's default and its name are one card), so aliases
    of one card that call themselves differently (ALSA's default, pipewire and
    sysdefault, a Mac's aggregate device) can't be told apart. A refused output is
    never opened. Such
    a device is opened a second time: most systems mix the two, but one that a
    single program must have alone (an ASIO driver, a raw ALSA device) refuses, and
    the window says so. The show's channels are folded at a level that keeps a wide
    cue as loud as a stereo one (each cue divided by how many of its own channels land
    on each side, by its routing, so a second cue changes nothing of the first).
  - Send, MIDI Show Control and timecode cues are run in the audition but send
    nothing: the window says, in words, what each would have sent ("would send OSC
    10.0.0.5:53000 /cue/1/go"), so an audition never fires a console. Control cues
    act on the audition's own cues (a fade fades the auditioned cue, never the
    house's); their arm and disarm aren't made. Camera and live sound cues aren't
    auditioned, since the house may be using the device.
  - The picture is the display of the last picture auditioned, drawn at preview size
    and paced like the other previews: it gives way to the displays. With the window
    closed or its picture or the previews turned off, no picture is decoded at all: a
    film plays its sound alone, and a still or title keeps its time silently (a film
    already playing keeps its picture until it ends). When the previews give way under
    load, the picture is drawn less often but still decoded, so a film that starts
    then has its picture.
  - Auditioning from a cue's right-click menu leaves the playhead and the selection
    where they were (the right click selects the cue while its menu is open, as
    always; *Audition* puts them back, unless a GO moved the playhead meanwhile).
    Every way of stopping the house stops every audition too: Esc and *STOP ALL* in
    both interfaces and a display's window, OSC */stop*, MIDI Show Control STOP, the
    web remote's STOP ALL and a presenter remote's last Back. On a follower, whose
    STOP ALL is the primary's, Esc and the Audition window's *Stop all* stop its own. On a follower of a show network, Ctrl+Shift+A and the menu's
    *Audition* still work, here only.
  - The audition audio output is opened when it is chosen (and when NewQ starts),
    not at the first audition.
  - Tried with NewQ's test sound cards and a software graphics card, not with real
    headphones or a real interface.
- **Quitting during a show:** File ▸ Quit, Ctrl+Q (Command-Q on a Mac), the main
  window's close button and Alt+F4 ask first while cues are playing or show mode is
  on ("Cues are playing. Quit and stop them?"), and then about unsaved changes (Save,
  Don't save, Cancel; Save quits once the show is written, and a save that fails
  doesn't quit). These questions, and the ones for New and Open, are drawn in the
  window: the show plays on behind them, the keys still work, and Esc is Cancel.
  Closing a display's window in show mode or while cues play is ignored (the status
  bar says so) rather than switching that display off. A Save or Save As made while
  an earlier save is still being written (a slow USB stick or network share) is
  written as soon as that one has finished.
- **Control cues:** *Cue ▸ Add ▸ Control* makes a cue that acts on another
  cue (or the list) and takes no time: **Start** (fire it as if by hand),
  **Pause** and **Resume** (hold just that cue, picture and sound, while the
  rest play on; a group's children too), **Load** (get it ready ahead of time so it
  starts at once), **Reset** (stop it now and forget what was ready),
  **Go to** (put the playhead on it without firing it), **Arm** and **Disarm**
  (change whether GO and continues fire it), **Devamp** (a loop that is playing
  finishes its pass and goes on instead of going round again) and **Memo** (does
  nothing: a note in the list). Pick the action and the cue in the inspector.
- **Audio matrix and meters.** Tick **Matrix** on a video or audio cue and each
  channel of its file (up to 64, so 5.1, 7.1.4, stems and 16- or 64-channel
  multitrack WAVs work) becomes a row of a grid whose columns are the output
  device's channels (up to 64, for Dante), or its bus's. Click a dot
  to connect, drag the number for the level in dB, right-click it to disconnect.
  A stereo file can have sound effects as well; a file with more channels plays
  without them. Settings → Audio shows a level meter for each channel of each
  output.
- **Vamping a sound.** A sound that loops with no count (set the loop between the
  in and out points) can be **devamped** (a Devamp control cue, `/cue/N/devamp`
  over OSC, or MSC): it finishes the pass it is on and stops. Tick **Devamp plays on**
  and it goes on instead, at the end of the pass, into whatever the file holds
  after the out point, to the end of the file. The loop is read less than a
  second ahead, so a devamp in the last second of a pass can ride the next pass.
  For something before the loop, put slice markers on the cue (*Loops and
  slices*): an intro once, the vamp until devamped, an outro once.
- **Video with transparency.** A clip with an alpha channel (ProRes 4444, HAP
  Alpha, NotchLC, QuickTime Animation, a PNG sequence in a movie) is found by NewQ and
  shows through to whatever is under it, on its own or over other cues. It
  costs more to play than an ordinary clip (the picture is sent to the
  graphics card as four bytes a pixel, not one and a half), so a 4K alpha clip
  is a bigger ask of a modest machine than a plain one.
- **Hardware video decoding.** *Settings ▸ This computer ▸ Decoding* has a switch (saved for this
  computer, not in the show) that has FFmpeg decode video on the graphics card
  (NVDEC, VideoToolbox, D3D11/DXVA, VAAPI) where it can. It frees the processor
  for 4K and for many layers; each picture is still copied back to be composited,
  so it is not the zero-copy decoding of a native player. A file or card it can't
  do falls back to the processor. It is off by default and only the machine you
  will run on can say whether it helps: *Tools ▸ Test Mode ▸ Compare hardware decoding*
  measures it on that machine.
- **Cue lists.** *Cue ▸ New cue list* (or the **+** by the tabs) adds a list of
  cues with a playhead of its own; the lists are tabs above the cue list. GO, the
  playhead, the arrow keys and the web remote work on the list being shown; the
  other lists keep their place until you come back to them. Right-click a tab to
  rename a list, GO on it without leaving the one you are in, or delete it with
  its cues. Right-click a cue and *Move to list* sends it (a group with its
  children) to the end of another list. Cues in any list can be fired, stopped or
  targeted by number, and a *Go to* control cue on a cue in another list sets
  that list's playhead. A continue or the end of a list never runs on into the
  next list, and each list is numbered from 1. Over OSC, `/cuelist/N/go` and
  `/cuelist/N/select` take the lists in the order of the tabs, from 1.
- **Screen capture, for Spout and Syphon senders.** A camera cue can take **Screen ·
  the whole desktop** (on Windows also *a window by its title*; on a Mac, further
  screens too) as its source. It is how to bring in what another program on the
  same computer shows, such as a media server or a Spout or Syphon sender, by
  capturing the screen or window it draws on. NewQ does not read Spout or Syphon's
  shared textures themselves (that needs each one's own graphics interface, and
  could not be tried here); NDI is the better route when a sender can send it
  (many Spout and Syphon tools have an NDI bridge), and NewQ takes NDI sources
  directly. On Linux this needs an X11 session (not Wayland), and NewQ's own
  outputs must not be on the screen it is capturing.
- **Hap video, the fast way to play many big pictures.** A Hap file (QuickTime
  `.mov`, made by FFmpeg, Resolume, TouchDesigner and the like) holds frames the
  graphics card reads as they are, so playing one costs a decompress and an upload
  with no decoding or colour conversion. On a card that reads block-compressed
  textures (nearly all of them, and Metal on a Mac) NewQ plays Hap that way,
  with Hap, Hap Alpha and Hap Q, at any speed, in loops and with keyframed speed;
  anything else (or a card that can't) plays it like other video. Hap files are
  large (about 10 to 60 times an H.264 file's size), so use a fast disk. An
  ordinary video cue's file row has **Convert to Hap**, which makes a copy beside
  the original (`name_hap.mov`, sizes made a whole number of blocks) in the
  background and then plays that. Set `NEWQ_NO_HAP=1` to turn the fast path off.
- **NotchLC video.** The codec Notch and disguise render to (QuickTime `.mov`)
  plays like any other video: on an 8-bit display at 8 bits, on a 16-bit
  display (*Picture precision*) with its 12-bit luma kept (all 12 bits up to
  half white; above that the 16-bit picture's half floats hold 11), and with
  its transparency. The cue's file row says the codec (*NotchLC · 12-bit*), as
  the Media manager's row does for every film (it reads a file it hasn't yet). FFmpeg decodes it on the processor,
  not the graphics card as Notch does, and every NotchLC film is handed over
  as RGBA (its frames always carry an alpha plane, so NewQ can't tell an
  opaque one), so it costs about what ProRes 4444 does: twice that again at
  16 bits. NotchLC is already a playback codec, so *Convert to Hap* says to
  use it only if the computer can't keep up (Hap drops to 8 bits). Colours are
  converted as BT.601, as FFmpeg itself takes NotchLC. Tried only with NotchLC files
  NewQ's tests write (FFmpeg can't write NotchLC), never a file from Notch.
  *Known limit:* the FFmpeg NewQ ships (9.0.2) reads NotchLC's partly
  transparent pixels (soft edges, fades in the alpha) in a way FFmpeg has
  since corrected, so in a real file they may come out plainly wrong until
  NewQ moves to an FFmpeg with the correction; fully clear and fully opaque
  areas are unaffected, and the colours differ by a level or two at most.
- **Image sequences.** Numbered pictures (a render's frames: `shot_0001.png`
  to `shot_2400.png`, in PNG, TIFF, JPEG, DPX, OpenEXR, TGA or BMP) play as a video,
  at the frame rate you choose (25 to start with: 24, 25, 30, 50 and 60 are a
  click away on the cue's page, or type any from 1 to 240). Add one with
  *Cue ▸ Add ▸ Image sequence…* (pick any one of its pictures) or *Image
  sequence from a folder…*; picking a numbered picture with *Cue ▸ Add ▸ Image…* asks
  whether to use the whole sequence. A sequence is one unbroken run of
  numbers, with or without leading zeros, and only pictures named exactly
  alike (the same start and the same ending, `.png` with `.png`) belong to it;
  where numbers are missing, NewQ says which and plays the run you picked
  (at most 100,000 pictures).
  It plays like any video cue: in and out points, loops, speed (keyframed
  too), timelines, fades and jumps. PNG and TIFF with transparency keep it.
  For a 16-bit display, 16-bit PNG/TIFF and 10/12/16-bit DPX pictures keep
  all their bits, and OpenEXR's light past white is kept (*Picture
  precision*, below).
  The cue's page shows its pictures (`shot_####.png`), how many, the rate,
  and the gaps if any. In the Media manager a sequence is one row with its
  number of frames and their size; it is found again by its first picture's
  name, *Locate…* takes any one of its pictures, and *Copy all media into a
  folder…* copies it whole into a folder of its own. On a show network each
  picture travels like a file, and a computer plays the sequence only once
  every picture has arrived (until then it shows the *Media transferring*
  card). A show saved with a sequence and opened in an older NewQ shows the
  cue's file as missing; if that NewQ saves it, open it here again and the
  cue's page offers to play its pictures as a sequence once more.
- **Benchmark.** `newq --bench-video clip.mp4 --layers 4 --seconds 10 [--gpu]
  [--size 3840x2160] [--no-hap]` plays a file on several layers for a while and
  reports frames per second, dropped 60 Hz ticks, processor used (NewQ and the
  FFmpeg processes together), memory and, with `--gpu`, the time to upload and
  draw every layer. Run it on the computer that will run the show, with the
  files it will play, to see how many layers it can carry.
- **Speed, steady or keyframed.** A video or audio cue has a **Speed** (× 0.25 to
  × 4); sound keeps its pitch. Press **Animate** to ramp or keyframe it over the cue's
  own time: click the lane to add a keyframe, drag one, and choose how it eases into
  the next, as with an effect's numbers. A cue can start slow and speed up, hold,
  and slow again. The cue's length, scrub bar and fades follow, and the cue ends
  when the file does. Sound is time-stretched along the keyframes, so it is best
  between half and double speed (pitch is kept; very slow or fast sound gets
  grainy); the picture holds or skips frames to keep up. A loop follows the
  keyframes too, going round faster and slower; its bar then shows the place in the
  file's slice, and Devamp still ends it at the end of the pass (*Devamp plays on*
  isn't used with keyframed speed).
- **Animated position, scale, rotation and opacity.** The *Animate* section of a
  picture cue's *Geometry* tab puts any of the six on keyframes over the cue's own time
  (the same lane as speed and effects); an animated track replaces the static value
  while the cue plays. A **Fade cue** can also move a playing picture to a position,
  scale or rotation over its duration (from wherever it is then), and can fade the
  target's audio **crosspoints** (the ones its matrix already has) to new levels
  live. A seek or a restart of the cue goes back to the cue's own settings. Speed
  can be keyframed but not faded by a fade cue.
- **Effects with keyframes:** the *Effects* tab of a cue's inspector takes
  any number of effects. **Picture:** *Blur* (a disc blur, up to 100 px),
  *Sharpen*, *Vignette*, *Pixelate* and *Negative*, drawn by the graphics card in
  the same pass as the picture. **Sound:** a *3-band EQ*, a *high/low-pass
  filter*, a *compressor*, *echo* and *reverb*, run on the cue's sound before it
  reaches its output. Each effect can be switched on and off, even while the cue
  plays, and put in order. Every number (blur radius, EQ gain, echo time…) has an
  **Animate** switch: it becomes a lane of keyframes over the cue's time, where
  you click to add a keyframe, drag one to move it in time and value, right-click
  to remove it, and choose how it eases into the next. The white line is the cue's
  own time while it plays. Effects follow the cue's time, so a scrub or a loop
  carries them with it. There is no fixed limit on how many run at once: a
  plain picture is read once a pixel, a blur reads it up to about fifty times, so
  a few big blurs ask a lot of a slow graphics card, and long reverbs and echoes
  take a little memory when a cue starts. NewQ watches for trouble and says so in
  the status bar: *graphics behind* when frames start arriving late while effects
  are running, and *audio at N% of its time* when NewQ's mixing of the sound takes most of
  the time it has (above about 90% it breaks up; measured over a few buffers, so a moment
  the system held the sound up doesn't count as NewQ's mixing). Adding or removing a *sound*
  effect applies the next time the cue plays; everything else is live.
- **Live audio:** *Cue ▸ Add ▸ Live audio* plays an audio input (a Dante Virtual
  Soundcard or Dante interface, a mixer's USB output, a line input) on one of the
  audio outputs, from the input channel you choose (and the next). It has the
  volume, fades, output and channels of any audio cue and runs until stopped
  or for a time. The input is opened when the cue starts, not ahead of GO. If the
  input and output are on different clocks a little sound is dropped now and then
  so the delay doesn't grow; on one Dante device they stay together. Tested without
  hardware (the channel and sample-rate conversion and the cue's lifecycle), not
  against a real input.
- **Slide shows:** *Cue ▸ Add ▸ Slide show…* takes any number of images (chosen
  together, put in name order) and makes one cue that crossfades through them.
  Set one *Fade* (how long each slide takes to fade in over the last) and one
  *Duration* (how long each is shown in full before the next starts) for the
  whole show, and give any slide its own: change its fade or duration in the
  slide list (it turns yellow; Reset puts it back to the show's). The same list
  adds images, removes them and puts them in order, and says how long the
  show runs. A slide show is a group of image cues whose start times and
  fades are worked out from those settings, so each slide is still an
  ordinary image cue to give a position, size or colour (its timing is the
  slide show's). It plays once and the last slide fades out (in a slide show
  that advances on GO, below, the last slide stays until something else replaces it).
  *Advance* chooses what starts the next slide: **Automatically** (the above)
  or **On GO**, for a speaker stepping through a presentation: the first GO
  shows slide 1, each GO after it shows the next slide (crossfading as set),
  Back (the Left arrow, or a remote's back button) shows the one before, and
  after the last slide GO goes on to the next cue. Nothing advances by itself,
  and the durations aren't used. While such a slide show is on, GO and the
  remote step through its slides instead of firing the next cue; Esc, as ever,
  fades everything out.
- **Slides from a PowerPoint (or Keynote, OpenDocument, PDF) file:** *Cue ▸ Add ▸
  Slides from a presentation…* (or *From PowerPoint…* in a slide show's
  inspector) turns the file's slides into pictures. **A PDF needs nothing
  else:** NewQ draws its pages itself, so on a computer with no office program
  save the presentation as a PDF (every presentation program can) and choose
  that. A `.pptx` is drawn by the program on this computer: PowerPoint on
  Windows, PowerPoint or Keynote on a Mac, else LibreOffice (whose PDF NewQ
  draws). The pictures go in a new folder beside the file for each import
  (`<name> slides/import-…`) and become a slide show named after it. For a
  `.pptx` the file's own timing is used: a slide's *advance after* time becomes
  its duration, its transition time its fade, and hidden slides are left out;
  a deck with no *advance after* times in it (a speaker's deck) comes in
  with *Advance* set to **On GO**, one with times comes in **Automatically**.
  Animations, video and sound inside a slide are not kept, only the picture.
  Set `NEWQ_SLIDE_EXPORTER` to a program of your own (it is given the file and
  the folder) to use another. The office program may flash a window while it
  works. PDF drawing and the LibreOffice route are tested (and compared with
  poppler's pictures: the same); the PowerPoint and Keynote routes have not
  been tried on Windows or a Mac. A PDF has no timing, so it comes in as a
  slide show that advances on GO.
- **Windows "protected your PC" warning:** the Windows download isn't signed
  yet, so SmartScreen says *Unknown publisher* the first time. Right-click the
  downloaded zip ▸ *Properties* ▸ tick *Unblock* ▸ OK, then unzip, or choose
  *More info ▸ Run anyway*. The release workflow signs `newq.exe` when the
  repository has the secrets `WINDOWS_CERT_PFX` (the certificate as base64) and
  `WINDOWS_CERT_PASSWORD`; a new certificate still shows the warning until
  it builds reputation, unless it is an EV certificate.
- **New interface (optional):** *Window ▸ Interface ▸ New* (or *Settings ▸ Interface ▸ Classic
  or new*) swaps the panes for three
  views under one strip (the strip has GO and what it will fire, Stop all,
  Pause and *Show mode*; *Classic interface* switches back).
  The same show and settings, kept per computer, and nothing in the show file
  changes. *Editor* is the cue list with the inspector under it and, beside it, the picture of
  a display (a preview of its own, with the same modes as the Preview pane, paced like every
  preview; click *Picture* to fold it away) above what is playing. *Operator* is for running a show: the next cue large, a big
  GO, the cues after it, what is running with the time left (with Fade out and
  Stop), the picture of the display, and lights for FFmpeg, the audio output,
  each display's monitor and each audio device. *Patch* draws cues, displays
  and audio outputs and the gear they reach (the monitor and any stream or
  recording of a display, the audio device with its level); drag from the dot on
  a cue to a display (a picture) or an audio output (its sound) to route it, and
  click a cue to select it. With timelines set to open as a workspace, a fourth
  view, *Timeline*, is the timeline workspace (see *Timelines*). *Settings* opens in place of the view. Routes
  can't be changed in show mode. The *Window* menu says the same things: in the new interface
  it lists the views (*Editor*, *Operator*, *Patch*, and *Timeline* when it is a view), the
  *Timeline* editor under the cue list, the *Cart*, *New preview window* and any windows of
  their own that are open (untick one to close it); the classic interface's pane ticks and
  *Reset layout* aren't there, since there is no dock to put a pane in. *Window ▸ Cart* puts
  the cart along the foot of the Operator view, under the GO (two rows of buttons fit at
  1280×760, more scroll; drag its top edge to make it taller), and *Cart ▸ Pop out* gives it a
  window of its own. Checked by drawing every view in tests, a test that drags routes, one that
  clicks every Window item and sees the window change, and one that fires and stops a cue from
  the Operator view's cart; the views by eye on Windows, the Window menu and the cart under
  Xvfb; not on a Mac.
- **Panes you can rearrange and pop out:** the main window is a set of panes
  (*Cue list*, *Inspector*, *Preview*, *Active*, the *Cart* and the *Settings*)
  that tile it: drag a pane's tab onto another to move it, beside or above or
  below or as a tab, and drag the lines between panes to resize. Making one
  bigger makes its neighbours smaller, so nothing overlaps. *Double-click a
  tab* (or right-click it ▸ *Pop out to a window*, or *Window ▸ Pop out*) to give a
  pane a window of its own, e.g. the preview on a second monitor; *Dock back*
  (or closing that window) puts it back. The *Window* menu shows and hides
  each pane and has *Reset layout*. The arrangement is remembered on this
  computer (not in the show file).
- **Frame rate readout:** the top of the *Preview* pane says how many pictures a second
  are being drawn, on the display's own window if it has one (the number to
  trust for what the audience sees) and otherwise in the main window. *Settings ▸
  Interface ▸ Previews ▸ Frame rate on the display* writes the same figure in the top left
  corner of each display's picture, only while something is playing and never on an idle
  display; it is off by default and kept per computer, so don't leave it on in a show.
- **Statistics window:** *Tools ▸ Statistics* opens the live figures Test Mode shows while
  it runs, for an ordinary show: memory, processor, FFmpeg's processes and processor, the slowest
  frame, late frames, audio load, sound dropouts, cues and layers playing, and the frame rate of each display.
  It measures every 2 seconds while it is open and not at all when it is closed, and can also
  write a log file (`newq-stats.csv` in the log folder, the same file `NEWQ_STATS` makes).
- **Output windows on a Mac** are borderless windows above the menu bar, on every Space, so the
  menu bar and Dock are hidden on the output display and not on the display with the controls,
  and opening Finder or a swipe up for Mission Control does not bring them back over a show.
- **Closing a laptop's lid mid-show** (the built-in display goes away) leaves the display where it
  is. The system moves the main window onto the remaining display, which used to make NewQ treat
  that display as the main window's and drop the display from it; now the display stays, the main
  window stays behind it, and the window goes back to its own display when the lid opens.
- **Output windows go back over their display (Mac):** NewQ checks every pass that each output
  window still exactly covers its display, and puts it back if the system has moved it, which is
  what happens when a laptop's lid closes and opens (the external display's place changes). The
  system's own "displays rearranged" notice makes the check immediate, and a window the system moves is
  put back the moment it moves (at most four times a second). Output windows are backed with black, so
  the gap while the system brings a display back shows black, not the desktop. `newq.log` says when a window
  was put back, and when waiting for a frame on a display took over 100 ms (the system
  reconfiguring displays holds the picture for about half a second when a lid closes: that part
  is the system's).
- **Awake while showing:** while any output window is open NewQ holds the computer and its displays
  awake (screen saver, dimming and sleep can't interrupt a long black hold), shown as "☀ awake" in
  the status bar and turned off in *Settings ▸ This computer ▸ Power*. Editing a show with
  only the preview doesn't hold it. If the computer sleeps anyway, `newq.log` says so.
- **On battery:** a laptop with its lid closed keeps showing on an external display only while
  plugged in; on battery it sleeps, and nothing can prevent that. While outputs are open on battery
  the status bar and the Settings sidebar (beside *This computer*) warn, and the log says when the power source changes.
- **A frozen program is looked at (Mac):** if the main loop is silent for 1.5 seconds while a display
  is showing, NewQ runs macOS's `sample` on itself and saves what every thread was doing as
  `newq-freeze-<time>.txt` in the log folder (at most five a run); Test Mode copies the ones made
  during a test into its folder and lists them in the report. Send them with the log when a show
  freezes: they say which call the program was stuck in.
- **The pointer stays hidden on a display** when a lid is closed or opened: it is hidden again each
  time the system says the displays were rearranged.
- **Stalls are explained in the log:** when the main loop stops for more than 100 ms,
  `newq.log` says which parts of the loop took the time (*event loop stalled for 4815 ms:
  drawing the control window 4790 ms…*) and how much of it was spent outside NewQ's own
  code, how long the main thread itself worked, whether a thread that only sleeps was held up
  too (then the whole program was), inside the show engine which step and cue took the time,
  and the slowest picture made; a cue that takes more than 100 ms to start says so. A sound
  device's dropout is logged with its buffer size and whether NewQ's mixing was slow or the
  system called for sound late.
- **Settings:** every setting is in one place, *Settings ▸ Open settings…*
  (**Ctrl+,** to open and close it). It takes the place of the cue list, so GO,
  Stop All and the live preview stay where they are and a setting can be tried
  while the show runs; *Close settings* returns. A sidebar groups the pages, and
  says which are kept where:
  - Saved in the show file: **Show** (*Show*: its name, how long Stop All takes
    to fade, the guard against a second GO, layers; *Media*: whether every file can be found, and the folders
    every computer keeps; *Show network*), **Picture and sound** (*Displays*,
    *Sub displays*, *3D stage*, *Audio outputs* and *Sync*) and **Remote
    control** (*OSC*, *MIDI* with MIDI Time Code and LTC, and the *Web remote*).
  - Kept on this computer, whatever show is open: **This computer**
    (*Interface*: where a timeline opens and how its view follows, the classic or
    the new interface, the previews; *This computer*: keeping it awake, hardware
    decoding, whether a show may run a streaming server or programs here, the
    log folder and how much the log says). A show opened on another computer
    finds these as that computer has them.

  Beside a page the sidebar shows what needs attention or is on: a red warning
  when a display's monitor is missing, the 3D stage's venue won't load, files can't be
  found, a listener failed to start or the computer is on battery, a green *on*
  for a listener that is working, and counts of displays and audio outputs. The
  *Settings* menu lists the same pages, in the same groups with the same two lines
  under them, and jumps straight to one.
- **The menus.** *File* (new, open, save, export the cue sheet), *Edit* (undo, copy and
  paste, find, renumber, show mode), *Cue* (*Add ▸* every kind of cue, grouped by what it
  plays; new lists and timelines; arming, grouping and moving the selected cue), *Window*
  (classic or new interface; then the classic interface's panes, new preview and reset, or the
  new interface's views, timeline, cart and new preview window; where a timeline opens),
  *Tools* (*Media manager…*, *Test Mode…*, *Statistics*), *Settings* (every page) and
  *Help* (*About NewQ…*, *Keyboard shortcuts…*, which is the table under Keyboard below,
  and *Open the log folder*). Both interfaces have the same menus; only the *Window* menu's
  middle differs, showing what the interface in use can show.
- **Cue list with a GO button.** Space (or 0) fires the cue at the playhead and the
  playhead moves on. Cues can have pre-waits and can **auto-continue** (fire the
  next cue at the same time) or **auto-follow** (fire the next cue when this one
  finishes). A playing cue's row is its progress bar (a cue with no end, such as a still,
  glows gently instead), and the Active panel shows each one's bar with where it is at the left
  and the time left at the right. Beside each name is a small picture of a video or image cue,
  or the shape of an audio cue's sound, made in the background (never in Show mode) and hidden
  on this computer by *Settings ▸ Interface ▸ Cue list*. Words too long for their column end in
  "…", with the whole of them on hover.
- **The status bar** is a row of short chips, each a mark and a few words coloured by how serious
  it is (green all well, amber worth a look, red wrong), with the whole message on hover or a
  click. With several messages their count comes first; click it to read them all, the most
  serious first. The show's file, the sound device, the show network and FFmpeg sit at the right.
- **Cue types:** Video, Image, Audio, Text, Fade, Stop, Wait and Group.
- **Built-in transitions on every video/image cue:** no extra cues needed to
  change what's on screen. Each cue chooses how it enters its display:
  - **Crossfade** (the default for new cues): fades in while everything else on
    that display fades out and stops.
  - **Dip to black** / **Dip to white**: the display fades to the colour, the new
    content replaces the old underneath, then fades up from the colour.
  - **Wipe**, **Iris** and **Clock wipe**: the new content is wiped on across the
    display at its own level, over the transition time and on the cue's fade curve.
    What it covers is wiped off by the same wipe as it goes (a film holding its
    last frame if it ends first), its sound fading with the wipe, and stops when
    the wipe ends, as a crossfade hands over. Stop or fade out the incoming cue
    part way and what it covers goes or fades with it; hold it and both hold. A wipe goes left to right, right to left, top
    to bottom, bottom to top or corner to corner; an iris opens from the middle or
    closes to it (round on any display); a clock wipe sweeps round the middle from
    twelve o'clock, clockwise or anticlockwise. *Soft edge* (Time & loops tab)
    blurs the edge by a share of the way it travels. The wipe runs across the
    display, not across the picture: a picture smaller than its display (a
    letterboxed film, a line of text) is wiped on where it is, and what it covers
    is wiped off the whole display behind the same edge.
  - **Cut**: replaces what's showing instantly.
  - **Fade in over**: fades in on top and leaves what's showing running (for layering).

  Crossfades and cuts wait for the incoming content's first frame, so there's
  never a gap. Set the time and curve per cue, or right-click a cue in the list
  to change its transition. A fade's curve (a cue's own fade in and out, a fade
  cue's) is **S-curve** (the default), **Linear**, **Equal power**, **Exponential**
  or **Logarithmic**. Each fades out as it fades in, played backwards. Linear and
  S-curve move a sound's level evenly in dB, as they always did; the other three
  move its gain. A sound faded in from silence (-60 dB) to 0 dB is, part of
  the way:

  | Curve | ¼ of the way | ½ way | ¾ of the way | What it is |
  |---|---|---|---|---|
  | Linear | -45 dB | -30 dB | -15 dB | even in dB |
  | S-curve | -50.6 dB | -30 dB | -9.4 dB | eased at both ends, in dB |
  | Equal power | -8.3 dB | -3 dB | -0.7 dB | gain a sine: two sounds crossfading keep their loudness |
  | Exponential | -48.2 dB | -24.1 dB | -10 dB | gain the fourth power of the time: slow, then fast |
  | Logarithmic | -12 dB | -6 dB | -2.5 dB | gain straight: fast, then slow, as heard |

  A picture's opacity follows the same names (equal power a sine; exponential
  slow then fast, logarithmic fast then slow).
- **Built-in fade-out on every cue:** used before the media ends naturally, and
  whenever you fade the cue out by hand (the *Fade out* buttons in the inspector,
  the Active panel and the right-click menu). New Stop cues default to fading
  everything out with each cue's own fade-out.
- **Timecode cue.** Makes timecode from a start position at 24, 25, 29.97 (drop
  frame or not) or 30 fps, for as long as you say (or until stopped): MIDI Time Code
  on a MIDI output, LTC (the time as sound) on one channel of an audio output at a
  level you set (*Sends*: MIDI Time Code, LTC or Both), or both at once from the same
  start. Stopping the cue stops the clock and pausing the show holds it. For desks
  and recorders that chase timecode. LTC is made sample by sample, so it keeps to the
  sound card's clock. (Tested against our own MTC and LTC readers and a timing test;
  not with real hardware here.)
- **Program (script) cues.** A Send cue's *Program* tab runs a program with arguments
  when it fires (no shell, so name a script for pipes; quotes keep words together),
  stopped after 60 seconds, with failures in the log. Because a show can come from
  anywhere, it does nothing until *Settings ▸ This computer ▸ Allowed here ▸ Let send
  cues run programs* is ticked on this computer (a per-computer setting, not stored in
  the show).
- **OSC feedback.** *Settings → OSC → Feedback*: give a `host:port` and NewQ sends
  the show's state there as OSC: `/newq/playhead <number> <name>`, `/newq/paused`,
  `/newq/running`, `/newq/cue/<number>/status` (idle, prewait, playing) and
  `/newq/cue/<number>/progress` (0 to 1), `/newq/go <what> <then>` (what GO will do
  now, as the transport says it: "Continue Act 1", or "Act 1 is running" and "GO does
  nothing until it pauses"), and for each timeline list (and each timeline group
  while it runs, pauses or fades out) `/newq/timeline/<list name|group's cue
  number>/state` (`stopped`, `stopping`, `at_end`, `cueing`, `running`, `looping`,
  `last_pass`, `paused` or `parked`) and `/newq/timeline/<…>/position` (seconds, in
  tenths); spaces in a name become `_`, and a name that another timeline has too
  (two lists called the same, or a list named like a group's number) is replaced by
  `list:<id>` or `cue_id:<id>`, so no two timelines share an address. At most ten times a second and only what
  changed, with everything repeated every five seconds so a controller started late
  catches up. For TouchOSC pages, tally lights and other desks. (Only tested here
  against a loopback listener, not a real controller.)
- **Fade cues** are still available for dimming or ramping another cue's
  opacity and volume mid-cue.
- **Stop All / Panic** (Esc) fades everything out; press it again to stop instantly.
- **A second GO that comes too soon** can be ignored: *Settings ▸ Show ▸ GO*,
  *Ignore a second GO that comes too soon*, within 300 ms unless changed (50 ms to
  2 s). It covers the GO key, the GO button and GO from OSC, MIDI or the web remote
  alike, for a button that bounces or a finger that presses twice. Off unless
  turned on; it is saved in the show.
- **Displays and sub displays:** cues are sent to a **display** (*Display 1*,
  a name you choose such as *Stage TV*) or to a **sub display**, an area of
  one. Each display is assigned by hand to a monitor on the *Displays* page of the settings,
  so moving a show to another venue means reassigning each display once. *+ Add ▸
  Display* at the top of that page makes one and scrolls to it. A display's
  *Shows* says what it shows: *Its own cues*, *Part of* another display's
  picture (blended projectors, below), or *The 3D stage, from* a saved
  viewpoint (or *all of it*; see The 3D stage). A display that shows part of
  another's picture can't be given the stage: the menu greys it and says why.
  **Nothing is ever reassigned automatically.** If the monitor a display is
  assigned to is unplugged, what was sent to it **keeps playing, to no
  destination**: nothing is drawn on any other monitor, the status bar, the
  cue list and the display's own row say so, and the main window's preview
  still shows what it would show. When the *same* monitor is plugged in again
  the picture is back on it at once, mid-cue and in time; or choose another
  monitor for the display, or send the cues to another display. A display
  with no monitor assigned shows only in the main window (the default for a
  new one). A monitor is recognised by what it is, not by which port or position the
  system lists it in: its make, model and serial number from the EDID it
  reports (read from the registry on Windows, `/sys/class/drm` on Linux, and
  CoreGraphics on a Mac), which also gives displays their real names. A
  display assigned before this was known learns its monitor's id when that
  monitor is connected (the log says so). If a system tells nothing, the name
  it reports is used. Monitors of one model without serial numbers can only
  be told apart by their order, so a display assigned to one of such
  look-alikes is only used while all of them are connected. A
  display can't cover the monitor NewQ's main window is on; it stays in the
  main window and the panel says so. The main window has a live preview of
  any display or sub display; with more than one, a menu above it picks which.
  The preview keeps the display's own shape at any size of its pane (a sub display
  that shows part of another's picture: that part's shape), as large as fits, with
  black bars beside it or above and below. The pane's header has three modes:
  *One display* (chosen in the menu), *Multiview* and *3D stage* (the show's
  3D stage). *Multiview* shows every display at once in a grid, each under its
  name and in its own shape, as many columns as the pane's width allows (up to
  sixteen displays); *One display* goes back to the one chosen. While a display's
  corners are being edited the first Preview pane shows only that display, and
  goes back to its mode afterwards.
  There can be several Preview panes: *+* in a pane's header, or Window ▸ *New
  preview*, opens another beside the first, each with its own mode and its own
  display, and each can be popped out to a window of its own (double-click its
  tab) and closed again with its tab's ×. The modes, the displays chosen and
  where the panes are are kept per computer, with the window layout, not in the
  show; the multiview's arrangement is the show's, and every pane in
  *Multiview* shows the same one. In the new interface the Operator view's
  preview has the same modes, and *+* or Window ▸ *New preview window* opens a preview
  in a window of its own. There is no set limit on how many: each one is drawing
  work for the computer, and like every preview they make way for the displays
  (below).
  *Layout…* in the header (in Multiview) arranges the multiview yourself: from 2 to 16 tiles as a
  grid (2 × 1, 3 × 1, 2 × 2, 3 × 2, 4 × 2, 3 × 3, 4 × 3 or 4 × 4) or one large
  tile with three, four or five small ones along the bottom, and which display
  or sub display each tile shows (the same one may be in two tiles; a tile can
  be left empty). In the Preview itself, drag a tile onto another to swap them,
  and click a tile's name or right-click its picture to choose what it shows.
  The layout is saved with the show (*Automatic* goes back to every display in
  turn), so like other edits it can't be changed in show mode; a display that is
  deleted leaves its tiles empty. A show with no
  layout of its own shows every display, as before.
  The previews come second to the displays, but they are drawn as well as the
  displays leave room for. They give way only when a display really misses pictures
  people would see: a frame that was late *and* had a new picture to show (a
  film's next frame, a fade, a moving or animated layer, a clock, the 3D stage). A
  missed refresh while the picture stays the same doesn't count: a 25 fps film on
  a 100 Hz display shows each picture for four refreshes. What counts is the share
  of a display's new pictures that came late over the last three seconds, and the
  second after a cue starts or a timeline jumps isn't counted (pausing the previews
  couldn't spare the displays that). When it is too much while something plays (or
  NewQ's main loop is held up), every preview (single, multiview, 3D, the timeline
  workspace's monitor, in every Preview pane, in the main window or popped out)
  draws less, a step at most every three seconds while it goes on: 60, 30, 15, then
  5 pictures a second, then at half and a quarter of its size, then paused. Each
  keeps showing its last picture in between, so none goes black, and a display
  that only the previews show has its pictures copied to the graphics card no
  more often than that. The Preview pane says so ("Preview at 15 fps to keep the
  displays smooth", "Previews paused to protect the displays"). Two smooth seconds
  later they step back up a level, waiting longer (up to 20 seconds) each time
  the trouble comes straight back. Some displays miss pictures whatever the
  previews do (a system hiccup, a laptop lid, a screen without its graphics
  driver): when the misses go on at the same rate with the previews paused for a
  few seconds, the previews weren't the cause, so they come straight back
  ("Previews back: the displays' missed pictures aren't theirs") and that rate is
  let be; clearly more trouble steps them down again, and if it rises as soon as
  they are back they were the cause after all.
  Settings ▸ Interface ▸ *Previews* (this computer's own):
  - *Previews* On or Off. Off draws no preview pictures at all; each preview
    says so, with a button that turns them back on. The displays don't change.
  - *Frame rate*: Automatic, or at most 60, 30, 15 or 5 a second.
  - *Resolution*: Full, Half or Quarter: the largest size every preview (the 3D
    view too) is drawn at; giving way never goes above it.
  - *Give way*: **Relaxed** (the default) when about 5% of a display's new
    pictures come late, **Strict** at about 1%, or **Off**: the previews never
    give way, and on a busy computer the displays may stutter.
  *Test pattern* shows a picture for lining a display up, with a dropdown of
  fourteen beside it and a *Number* checkbox that turns the display's number
  on the patterns off (greyed for the patterns with no room for one; choosing a
  pattern turns it on; it works the same on sub displays, and the choice is saved
  with the show). The first, and the one a display starts with, is *SMPTE colour
  bars (HD)*, the HD bars of SMPTE RP 219 (ARIB STD-B28) that broadcast monitors
  and cameras show: from the top, the 75% bars; 75% white with 100% cyan and blue at
  its ends (do full colours clip?); a grey ramp from black to white with 100%
  yellow and red at its ends (banding, and crushed blacks or whites); and 100%
  white beside the black-level (PLUGE) strips, with the display's number over
  them. *SMPTE colour bars, classic* is the 1978 pattern (the reversed blue row and
  the -I, white and +Q blocks). Both are 4:3 in the middle of any display, with
  grey filling the width either side (wider on 16:9 than on 16:10, wider still on
  an ultrawide or an edge-blended pair, where the HD bars' coloured ends stay
  16:9's width); a 4:3 display, or a narrower one, is all bars. They are drawn for
  a computer's full-range picture, where black is 0 and nothing can be below it:
  turn the display's brightness down until the +2% strip (HD) or the +4% strip
  (classic) only just shows against the black beside it. *Colour bars and
  number* is the one NewQ had before, for telling which projector is which.
  The others: *Grid* (squareness and where the picture lands), *Crosshatch*
  (a fine grid of one pixel lines, for straightness when setting a mesh or
  corner pin), *Checkerboard*, *Circles* (round when the shape is right),
  *Grey steps* (eleven steps, for brightness and contrast), *Grey ramp*
  (banding), *White* and *Black* (uniformity, black level), *Red, green, blue,
  cyan, magenta, yellow* (colour balance and dead pixels), *Edges and safe
  areas* (the edge, 90% and 80%, for overscan) and *Focus lines* (one and two
  pixel lines both ways). The grid, circles, edges and bars show the display's
  number as well. Crosshatch and Focus lines are drawn at the display's own
  pixel size (up to 4K) so each line is a real pixel line; the others are
  drawn smaller and stretched. The patterns are checked against what they should
  contain, not against a calibration meter: use a meter for real colour or
  brightness work. Shows from before displays and outputs were one
  thing are converted when they are opened, with the same cues pointing at the
  same things: an output becomes a display on its monitor (or a sub display if
  it was on one; a second output that shared a display becomes a sub display
  covering all of it), and one that was *Automatic* gets the first monitor the
  main window isn't on, once (the log says what was done).
- **Scrubbing:** each playing cue's **progress bar in the Active panel is also
  its scrubber**: click or drag it to jump around in a video, a sound or a
  timed still (it works while paused; a camera and a cue that is fading out
  can't be scrubbed). A **loop with a set number of plays** has a bar over all
  of them; a **loop that never ends** has a bar one pass long that moves as it
  plays and wraps round with each pass (the text says which loop it is on and
  the time in all), and clicking it jumps to that point in the pass, after
  which the loop carries on as before. Scroll over a bar to move that cue by the
  wheel. Hold **Shift** while dragging or scrolling to move every cue that can
  be scrubbed by the same amount, keeping their positions relative to each
  other.
- **Corner pin (keystone) per display:** click *Corner pin…* and drag the four
  corners on the display's preview (hold Shift for fine moves), or type exact
  positions. Click a corner to select it, then the arrow keys move it one
  pixel at a time (Shift + arrow: 5 pixels); this works on sub display
  areas too, where clicking inside an area selects all of it. The warp is
  perspective-correct, applies to everything on the display, and shows on the
  preview too; turn on *Test pattern* to line it up on the real screen.
  *Reset* returns to the full screen.
- **Mesh warp:** in the same editor, choose *Mesh* instead of *4 corners* for
  walls and screens that aren't flat or square (a curved cyclorama, a column,
  a corner, a dome segment). The picture is bent through a grid of points,
  3 × 3 to start with and up to 33 × 33; drag any point on the preview (Shift
  for fine moves, arrow keys after a click, or type pixels). Between the points
  the picture follows a smooth curve that passes through every one. To put
  a point exactly where the surface bends, *Ctrl-click* (*Cmd* on a Mac) the
  preview there: a point appears at that spot and the shape stays as it was
  (give or take a little on a strongly bent mesh). A grid can't have a lone
  point, so a new column and a new row cross at it, unless one already runs
  close by. *Remove column* / *Remove row* takes one out. Changing the grid size keeps the shape.
  On a fine grid the points crowd on the preview: a click takes the point nearest to it,
  and the points are drawn smaller. A NewQ older than 0.30 shows a mesh finer than
  9 × 9 as no mesh at all.
  *4 corners* goes back to a keystone using the mesh's corners, and *Flatten*
  puts every point back. Like the corner pin it applies to everything on a
  display and shows in the preview. A sub display is shaped by its area, not
  a mesh. Without a projector to look at, only the maths and a software GPU
  have checked this; the real test is a surface and a test pattern.
- **Edge blending (several projectors, one picture):** for a picture wider
  than one projector, overlap two or more projectors and let each show a part
  of it. *Settings ▸ Displays ▸ + Add ▸ Blended projectors* sets up a pair: a *Wide picture*
  display (send your cues to this one) and a *Left* and *Right projector*, each
  showing part of it, overlapping by 15%, with their overlapping edges faded.
  Give each projector its monitor as usual. To build your own, choose *Shows →
  Part of …* on a display and set which part (position and size in pixels of
  the picture); the picture's own size is set on the display it is a part of
  (*Picture size*), and can be any size, not tied to a monitor. Each display's
  *Edge blend* has the width to fade in from the left, right, top and bottom
  (the width of the overlap) and the projector's gamma (2.2 suits most): the
  fades are shaped so that the light of the two projectors adds up to an even
  picture in the overlap, which is what makes the join invisible. The wide
  picture's *Test pattern* is drawn across the projectors so you can line up
  their overlap (with each projector's corner pin or mesh warp, if it needs
  one), and a display's own test pattern is drawn on that display alone. Cues
  can't be sent to a display that shows part of another's picture, only to the
  picture itself; colour matching between projectors is not done. The preview
  in the control window shows what a projector shows, not the fade: look at
  the screen. The fade and the parts were checked in tests against a software
  GPU, not against projectors.
- **Black level (edge blend):** a projector showing black still gives some
  light, so in a dark scene the overlap, where two projectors' black adds up,
  is a grey band. *Edge blend ▸ Black level* (off at 0) raises the floor of
  the rest of that projector's picture, outside its faded edges, to match:
  put a black picture up and raise it on each projector until the band is
  gone (it is how bright the projector's black is, as a share of its white;
  usually well under 1%). The light is added, not the signal, so the rest of
  the picture matches the overlap at every brightness (within the projector's
  black level), and white stays white. It matches overlaps of two projectors; the
  corner where four meet in a 2 × 2 grid stays a little brighter. Tried only
  in simulation (the sums, and a software GPU).
- **Picture precision (8-bit / 16-bit):** a display's *Picture precision* in
  *Settings ▸ Displays* (8-bit unless you change it; a sub display follows its
  display). At *16-bit* the display's picture is composited at 16 bits a
  channel: fades and crossfades, the edge blend, the black-level lift, the
  corner pin and mesh, and its MPCDI or mapped projector's picture are
  worked out without rounding to 8 bits on the way, so a dark gradient
  doesn't band where they stretch it. It goes to the monitor at 8 bits with
  a fine, fixed dither pattern (the same every frame, so a still picture
  doesn't shimmer on a projector) that hides the steps. *16-bit, to a 10-bit
  monitor* sends 10 bits instead where the computer offers a 10-bit output
  for the window (else it dithers to 8 as *16-bit* does): use it only for a
  monitor or projector you know takes 10 bits over its cable, as the
  computer offers 10 bits whatever the cable carries and its own step down
  to 8 may band. Films of more than 8 bits (ProRes 422/4444, HEVC Main 10,
  DNxHR HQX/444, NotchLC) sent to a 16-bit display (or to a picture 16-bit
  projectors share) are decoded at 10 bits rather than 8 (NotchLC, which always has transparency, at 16, keeping its 12); still pictures and
  image sequences of more than 8 bits (16-bit PNG or TIFF, 10, 12 or 16-bit
  DPX) at their full 16 bits. **OpenEXR** (`.exr`, stills and sequences) is
  read as the light it holds, 1.0 being SDR white: on a 16-bit display in HDR
  the brighter parts go above SDR white (as bright as the signal goes, then
  clipped: the monitor's own limits do the rest), when drawn straight onto
  that display (through a mapped projector's or MPCDI picture or the 3D
  stage they stop at white); on an SDR display, an
  8-bit display, a stream or a preview everything from white up is shown as
  white (clipped), never wrapped round. An EXR's colours are taken as
  BT.709/sRGB primaries (an ACEScg or P3 render looks off), its transparency
  is kept (pixels with no opacity but some colour, as additive glows are
  rendered, show nothing), and it is read at full size and made the
  display's size by NewQ itself: an HD EXR sequence just keeps up at 25
  frames a second on a 4-core computer, a 4K one does not (use 16-bit PNG,
  TIFF or DPX for those). An EXR larger than 8K (7680 × 4320 pixels' worth)
  is refused, saying so: it would be read whole into memory. A sequence
  whose pictures change size or channels part way is fitted to its first
  picture by FFmpeg, and those pictures lose their light past white.
  *Cost:* such a film takes twice the memory and twice the upload of an
  8-bit one (a 4K frame is about 25 MB instead of 12, with transparency 66
  MB instead of 33; a 16-bit image sequence is sent whole, about 66 MB a 4K
  frame where 0.37 sent about 25), and the display's picture takes 8 bytes a pixel of
  graphics memory instead of 4 (16 MB more at 1080p, 66 MB at 4K) plus one
  more pass a frame. Not at 16 bits: previews in the main window, streams
  (*Send out*), Hap, cameras, NDI, and 8-bit pictures. A canvas on a screen
  of the 3D stage is decoded and drawn onto its screen at 16 bits while a
  16-bit display shows the stage (else at 8, as before); the projectors'
  light in a 3D view stays 8-bit; a computer whose
  window only offers an sRGB format isn't dithered. At 8-bit every pixel is
  drawn exactly as before, with one exception: an 8-bit display showing the
  same film as a 16-bit one shows the film's 10-bit frames rounded to 8
  bits (without the dither) rather than FFmpeg's 8-bit decode. Tried only on
  a software graphics card: no real 10-bit monitor, projector or HDR display
  has been used with it.
- **HDR output (SDR / HDR (PQ) / HDR (HLG)):** a 16-bit display's *Dynamic
  range* in *Settings ▸ Displays*, beside *Picture precision* (SDR unless you
  change it; greyed out until the display is 16-bit; a sub display follows
  its display). *HDR (PQ)* sends the picture in BT.2100 PQ ("HDR10"), *HDR
  (HLG)* in BT.2100 HLG, for an HDR monitor or projector with the computer's
  own HDR switched on (Windows' *Use HDR*, a Mac's HDR display): the SDR
  picture is placed in the HDR range with its white at *SDR white* (203 nits
  unless you change it, ITU-R BT.2408's level for SDR pictures in HDR; for
  HLG, where a 1000-nit HLG monitor shows that level: 203 nits is 75% of the
  signal, and a grey shows the same nits as in PQ) and its colours unchanged
  (BT.709 inside BT.2020). Nothing is made brighter than that white, except
  an OpenEXR's light past it (above): it is the same picture, sent so an HDR display shows it as it should rather than
  washed out or too dark. HDR is sent only where the monitor is in HDR:
  NewQ asks the computer every few seconds while HDR is chosen. Windows
  offers PQ to every window (and would turn it back to SDR for an SDR
  monitor) and never HLG; NewQ sends PQ when *Use HDR* is on for that
  monitor. A Mac offers PQ and HLG to every window; NewQ sends them when the
  screen can show more than SDR white (EDR: an XDR display, or an HDR
  monitor with HDR on). On Linux the system can't say, so HDR is sent where
  offered. The display's row says what happened: "Sending HDR (PQ) to this
  monitor"; "Asked this computer for HDR (PQ); it can't say whether the
  monitor shows it"; or, with SDR sent as before, "This monitor isn't in HDR
  mode", "This monitor's computer offers no HDR output of this kind" or
  "...would not start it". Switching the system's HDR on or off is noticed
  within a few seconds where the system says (Windows, a Mac). Not in HDR:
  previews in the main window and streams (*Send out*). The note is given by
  the computer the display is on: for a display on another computer of a
  show network, look at that computer (or its log). *Tried only in
  simulation*: the sums are checked against the published PQ and HLG values
  and drawn on a software graphics card into the formats an HDR monitor
  takes; no HDR monitor or projector has been used with it yet, and where a
  Mac shows PQ's SDR white (EDR maps it to the screen's own white) is
  unverified.
- **MPCDI files (a camera line-up's warp and blend):** camera line-up systems
  (VIOSO, Scalable and others) write each projector's warp, blend and black
  level into an `.mpcdi` file (VESA MPCDI version 2). On a display's row in
  *Settings ▸ Displays*, *Use an MPCDI file…* picks one, and *Region* which
  of its projectors this display is (the first one no other display uses is
  chosen for you). While it is on, the file's warp, blend and black level
  replace the display's own corner pin, mesh and edge blend; these are kept as
  they were, and come back when *On* is unticked or the file removed. The
  show keeps only where the file is and which region: the file travels to the
  other computers of a show network like a cue's file, and the Media manager
  lists it (missing, *Locate…*, copied with the media). Until the file is read
  (or while it is still on its way to a display computer, or can't be found),
  the display uses its own corner pin, mesh and blend, and its row says why in
  words; a file that can't be used says what is wrong with it. Once read, a
  file that goes missing or is written again badly mid-show keeps its last
  line-up (the row says so, in red) until it changes again; only removing it
  or unticking *On* gives the display's own warp back. A display that shows
  part of a wider picture reads the file's places in that whole picture, and
  shows through the file exactly what it showed without it (its part, its
  own test pattern and its sub displays). A file replaced on the primary
  keeps its old line-up on a display computer until the new copy has come
  whole. The blend and black level are matched to the gamma in the display's
  *Edge blend* (both read in the alpha map's gamma, as the standard is read
  here: not yet checked against a real file). A map bigger than 10 million
  pixels (a per-pixel 4K map fits) or a file of more than 256 projectors is
  refused in words.
  The 2D profile is the one most systems write; the 3D profiles are read
  through each region's frustum, which was never checked against a real
  file. Tried only in simulation (files made in tests, a software GPU), never
  with a file from a real line-up system.
- **Align projectors with a camera (2D):** one camera that sees the whole
  projection surface (flat, curved or uneven) lines up projectors that
  overlap. *Settings ▸ Displays ▸ Align projectors with a camera…* opens a
  window: choose the camera (any NewQ can open for a camera cue), the size of
  its picture, and this computer's displays to align (each must be on a
  monitor here); *Look through the camera* shows what it sees, to aim it.
  *Start* (not in Show mode, on a computer following a primary or while Test
  Mode runs; while cues play it asks first, since the audience would see the
  stripes): each display in turn shows black, white and black-and-white
  stripes (Gray code, columns and rows, each with its inverse) over its whole
  monitor, the others black, and the camera takes a picture after each. Each
  pattern is taken only once its monitor has shown it, the camera's picture
  has changed from the one before (by more than the camera's own noise,
  which is measured), *Wait after a change* has passed (the camera's and
  projectors' own delay) and two frames in a row agree. A projector whose
  white changes nothing within *Give up after* is named as one the camera
  can't see, and the others carry on; stripes too fine for the camera are
  skipped. *Cancel*, closing the window, opening another show, or a display
  losing or changing its monitor stops it; either way the displays go back
  to what they showed, and nothing in the show is touched meanwhile. Then the
  result is shown on the camera's picture: each projector's outline, their
  overlaps (orange) and the canvas, the place of the picture (yellow): the
  largest upright rectangle they light together, or four corners you drag
  (*Use these corners*). *Apply* writes, in one step that Undo takes back:
  each display shows its part of one picture (the one they already share,
  whose size is kept, said when its shape isn't the canvas's; or a new
  display *Aligned picture* to send cues to), a 33 × 33 mesh warp you can
  still move by hand, and a *blend map* in its *Edge blend* (a grid of how
  much of its light it gives, made so the projectors' light adds up to one
  even picture across an overlap of any shape, even one projector inside
  another; *Remove* takes it off). An overlap narrower than about four points
  of the map is named: the fade is coarse there. A display with a blend map
  has no black-level lift. A NewQ older than this one (0.36.0 and before)
  draws such a display with no blend, and keeps nothing of it if it saves the
  show; the Network page names a computer of a show network that runs one.
  Only this computer's displays; no lens model and no 3D (the camera stands
  for the audience). Tried only in simulation (a simulated camera and
  projectors, with noise, blur, gamma, vignetting, a curved surface, a bump
  and a camera lens's distortion: there the meshes land within a projector
  pixel and the blends add up to one within 2%), never with a real camera or
  projector. `NEWQ_ALIGN_SIMULATE=1` offers a *Simulated camera* to try the
  steps without one.
- **Match the projectors' brightness and colour with the same camera:** with
  *Brightness and colour: Match them too* (on to start with) each display,
  after its stripes, also shows red, green, blue, a mid grey and white again
  (the first display's comes last of all), and the camera is opened in
  colour. NewQ measures the camera's own response from the stripes it already
  took (a stripe and its inverse add up to white and black, in light), so no
  grey card or settings are needed, but **lock the camera's exposure, gain
  and white balance**: an exposure that changes (white reading differently
  at the end, or the stripes reading differently from white) is refused in
  words, and so is a white at the top of the camera's range (lower its
  exposure). The result's *Brightness and colour* part has *Match* (100%:
  every part of the projection surface as bright as its dimmest part can be; 0%:
  brightness left alone; in between, part way) and *Colour*: *Brightness
  only*, *White (a gain per channel)* (each projector's white made the
  average of their whites) or *White and primaries (a 3 × 3)* (their red,
  green and blue matched too, as saturated as every projector can make
  them; not offered for a projector whose white is more than its red, green
  and blue added, such as one with a white segment). It says how even the
  projection surface's white is now and after (the darkest part as a share of the
  brightest), what the brightest white keeps, how far apart the whites are
  (ΔE), each projector's brightness and gamma, and *Show it as it would be
  after* shows the camera's picture as the match would make it. The figures
  after are worked out from the readings, not measured (at 100% they say
  fully even; in simulation the light on the surface came to 93%): look at
  the surface, or capture again to see. Nothing is ever
  made brighter: matching costs brightness. *Apply* writes, in the same Undo
  step, a *brightness and colour match* into each display's *Edge blend* (a
  gain map like the blend map, channel gains and maybe a 3 × 3, all worked
  in light; *Remove* takes it off), drawn with the blend at 8 and 16 bits,
  SDR or HDR. A display without one draws exactly as before. A NewQ older
  than this one (0.38.0 and before) draws a display with one unmatched and
  keeps nothing of it if it saves the show; the Network page names a
  computer of a show network that runs one. Limits: the camera's own lens
  falloff can't be told from the projection surface's, so a camera darker at its corners
  leaves the projection surface's corners brighter by as much (stop the lens down or zoom
  in a little; in simulation a camera 20% darker at its corners took the
  evenness from 95% to 90%); the colours are matched as the camera sees them, which is
  close to but not the eye (a camera isn't a colorimeter); the gains use the
  edge blend's gamma, and the window says each projector's measured gamma so
  it can be set. With *Match them too* ticked the camera is read in colour
  (three times the data of grey): untick it if a slow computer struggles
  with the camera. Tried only in simulation (projectors of different
  brightness, falloff and white point, a colour camera with a gamma and
  noise: there the projection surface's darkest white came within 10% of its brightest
  from under 60%, and the whites within ΔE 2 of each other from over 5), never
  with a real camera or projector.
- **Place the projectors on the 3D stage with the same camera:** when a display
  captured is a projector's on the 3D stage (its *Display*; a *Mapped*
  projector's display can be captured too, labelled with the projector), the
  result has *Place the projectors on the 3D stage*: NewQ works out where each
  of those projectors truly stands, which way it points and, where the light
  lands on screens turned different ways (a curved screen, two flat screens meeting at an angle),
  its throw and lens shift, with no points clicked for the projectors. First
  the camera's own place: the screens' corners are drawn on the camera's
  picture where the camera would see them from where NewQ thinks it is; drag
  four or more onto those corners in the picture (*These dots are right*
  takes them as they are, for a camera that hasn't moved since last time).
  Six or more on screens turned different ways also give the camera's field
  of view; otherwise enter it (*Field of view across*), since a wrong one
  moves every projector. Then *Place the projectors*: for each, how many of
  the camera's points it was placed from, how far off they were where it
  stood and are now (pixels), what of its lens was worked out, and how far it
  moves and turns; a projector the camera didn't see on any screen, or that
  can't be placed, is named and left as it was. *Apply to the 3D stage*
  moves them, with their lenses, in one Undo step (*Back to before line-up*
  on the Projectors tab puts one back too), keeps the camera's corners and
  place in the show for next time, and the Projectors tab says each was
  placed by the camera; refused if the stage was changed since. A mapped
  projector's display gets no 2D warp: the 3D stage is its picture. Limits: a
  pinhole camera (its lens's own distortion isn't modelled: use a long lens
  or a camera that corrects it), one camera that sees every projector's
  light, screens where they stand at home (not moved by a cue), and light on
  the venue model isn't used. Tried only in simulation (a known stage, camera
  and projectors, the patterns rendered in 3D through noise, blur and an
  occluder and read by the real decoding: projectors placed within 2 cm on
  a flat screen and within 5 cm, 0.2° and 1% of the throw on curved and
  angled screens, under a pixel against the truth), never with a real camera
  or projector.
- **Send a display out as video (virtual camera, OBS, streaming):** a display's
  *Send out* section sends its picture (the one cues are sent to, without any
  corner pin or blend) to a video call, OBS or a stream, as an FFmpeg output
  at the height and frame rate you choose (720 px tall at 30 fps to start with;
  a wide picture keeps its shape). It works for a display that has no monitor
  too, so a picture can go out without taking a screen. Destinations:
  - *Virtual camera* (**Linux only**): a v4l2loopback device, which Zoom, Teams,
    OBS and browsers then list as a camera. Make the device once with `sudo
    modprobe v4l2loopback video_nr=10 card_label=NewQ exclusive_caps=1` (the
    `v4l2loopback-dkms` package), choose it in the list, and tick the box
    *before* the call starts. NewQ can't have been tested on a real device
    here, only on the FFmpeg end of the pipe.
  - *Network stream (for OBS)*: MPEG-TS over UDP (H.264 if your FFmpeg has
    it) to an address and port. In OBS add a *Media Source*, untick *Local
    File* and enter `udp://127.0.0.1:5000`; OBS's own **Virtual Camera**
    then makes it a camera for Zoom or Teams. This is the way on **Windows and
    macOS**, where a virtual camera needs a signed driver or system extension
    that NewQ doesn't have. It runs about half a second behind.
  - *Streaming server (MediaMTX)*: publishes the picture, as H.264 with no
    sound, to a streaming server such as [MediaMTX](https://github.com/bluenviron/mediamtx),
    which then serves any number of viewers (VLC, OBS, a browser through
    WebRTC, a media player). Choose *RTSP*, *RTMP* or *SRT*, the server's
    address (the port follows the protocol: 8554, 1935, 8890) and a stream
    name; viewers then open, for RTSP, `rtsp://server:8554/name`. It encodes
    with libx264 if your FFmpeg has it (NewQ's bundled Windows and Linux ones
    don't: libx264 is GPL), otherwise the computer's own hardware encoder
    (VideoToolbox on a Mac, then NVENC, Quick Sync, AMF) or OpenH264, found by
    trying each; if none works the status bar says so, and a computer with
    none of them needs a Custom output or an FFmpeg with libx264 (`NEWQ_FFMPEG_DIR`).
    *Encoder* on that section picks one by hand (Automatic uses the first that
    works). If viewers get no picture, try *OpenH264 (software)*: a hardware
    encoder can pass NewQ's quick test and still send a stream nobody can show.
    (AMD AMF did exactly that until its *low latency* mode was dropped: it sent one
    keyframe and never another, so anyone who joined the stream late, or whose
    connection dropped and came back, saw nothing.)
    The log (`newq.log`) names the encoder used.
    NewQ's Mac FFmpeg can do RTSP and RTMP but not SRT (that needs libsrt);
    whether the Windows and Linux ones have libsrt isn't checked here. A very
    wide picture is sent at most 4096 wide. No password for the server (use a
    Custom output for one).

    **The server comes with NewQ.** Tick *Run the server in NewQ* and NewQ
    starts the MediaMTX in its download (a `mediamtx` program next to NewQ;
    `NEWQ_MEDIAMTX_DIR` points elsewhere) when the stream is on, and stops it
    with the stream, so there is nothing to install or set up. It serves the
    stream by RTSP, RTMP, SRT, HLS and a **web player** (WebRTC, port 8889 by
    default) that works in any phone's browser. If it can't start (a port is in
    use, or two of its ports are set the same) the section says why and NewQ
    tries again every ten seconds. Without the tick, NewQ publishes to a
    MediaMTX you run yourself at the address you give.

    Anyone on the network can watch the stream, but only this computer can send
    one to the server, and a second sender can't take the stream over from the
    first. The server stops when NewQ closes, when it crashes (on Windows and
    Linux) or, failing that, at the next start of NewQ. It opens network ports,
    so a show can't start one on a computer that hasn't been allowed: ticking
    *Run the server in NewQ* allows it (so does *Allow this computer to run a
    server* on that section, and *Settings ▸ This computer ▸ Allowed here*
    turns it off again). What the server said is added to `mediamtx.log` in a
    `mediamtx` folder inside NewQ's log folder.

    One server serves every display that runs its own: the first such display's
    adapter and ports are used for all of them. A change to a port is acted on
    once you have stopped changing it for a second.

    **Network adapter:** choose which of the computer's network connections
    the stream is served on (*Automatic* is all of them). A server run by NewQ
    then listens on that adapter only, and the player link and QR code carry
    its address; a server on this computer is also reached by it. If the adapter
    you chose isn't there (the network is down, or the show was made on another
    computer) the server does not start, rather than listening on every
    adapter. NewQ can't
    make FFmpeg send from a given adapter to a server elsewhere (its RTSP, RTMP
    and SRT have no such option): to a remote server the adapter only decides
    the address in the links.

    **Player link and QR code:** the section shows the link to the web player
    (`http://address:8889/name`) and to the protocol itself (`rtsp://…`), each
    with a *Copy* button, and *Show QR code* draws the player link as a QR code
    that a phone's camera opens, so nobody types the address. If the server is
    on this computer and no adapter is chosen the link uses the computer's
    address on the local network. *Test server* tries the server's ports
    (SRT is UDP and can't be tried) and says which answered.

    Checked here by publishing to FFmpeg's own RTSP and RTMP listeners and
    decoding what arrived, and by starting the real MediaMTX through NewQ,
    publishing through FFmpeg, loading the web player page and playing the
    stream back over RTSP (Linux, libx264), and on Windows with AMD AMF through the
    bundled MediaMTX (a viewer joining late, five viewers over RTSP, RTMP and HLS for
    three minutes with flat memory); **not tried on a Mac, nor with NVENC or Quick Sync,
    nor a phone scanning the code**.
  - *Record to a file*: writes the display's picture to a new
    file each time it starts, named by the day and time (`NewQ 2026-11-09
    14.05.09.mov`). Tick *Record sound* to put a copy of what one of the show's
    audio outputs plays into the file as AAC (the two channels you choose of
    that device, at the volume heard, so Mute All mutes it too); it is picture
    only otherwise. Picture and sound are both timed by the clock as they arrive, so a frame the
    computer skipped doesn't shorten the picture against the sound; they start
    together to within a fraction of a second. Choose the *Folder* (the Downloads folder if empty), the
    *Codec* (H.264 or H.265), the *Container* (MOV, MKV or MP4) and the
    *Bitrate*; the picture's size is the height set for the send-out, and
    *Record only part of the picture* keeps a rectangle of it (left, top,
    width and height as a percentage of the picture). Stopping closes the file,
    which can take a few seconds, and NewQ waits up to a minute for it (also when
    you quit). A name that is taken gets (2), (3) after it, so two recordings that
    start together keep their own files, and changing a setting while recording
    starts a new file. **MKV is the default because it survives NewQ or the
    computer stopping suddenly; a MOV or MP4 cut off before it is closed can be
    unplayable** (the panel warns of this when either is chosen). H.265 needs an FFmpeg
    with libx265 or a working hardware encoder (NewQ's Windows and Linux ones
    have only the hardware ones). A display has one send-out, so it can record
    or stream, not both. Checked here with H.264 and H.265 on Windows (AMD
    AMF and software), files read back by FFmpeg at the size asked, a cropped
    area included, and a tone recorded as sound in MKV and MOV (not yet from
    a real audio device); not tried on a Mac, nor with NVENC or Quick Sync.
  - *Blackmagic output*: sends the picture to an UltraStudio or DeckLink
    output such as an **Express Monitor** or **Mini Monitor**. These are
    video interfaces, not displays, so they never appear as a second screen;
    NewQ sends the picture to the device itself (SDI or HDMI), as other show
    software does. Like Blackmagic input it goes through FFmpeg's `decklink`
    output, which NewQ's own FFmpeg doesn't have (Blackmagic's SDK terms), so
    it needs an FFmpeg built with `--enable-decklink` in the folder named by
    `NEWQ_FFMPEG_DIR`, and Blackmagic's Desktop Video installed. *Find* lists
    the devices; give a size (e.g. `1920x1080`) if the display's own size
    isn't one the device has. The display's frame rate must also be one of the
    device's modes, and *29.97 / 59.94 style* divides it by 1.001 for modes such
    as 1080p59.94. Picture only, no sound. The Mini Recorder and Express Recorder
    are inputs, and use the Blackmagic camera support above. **Written from
    FFmpeg's documented output and not tried with any Blackmagic hardware.**
  - *Custom FFmpeg output*: the arguments that follow the input (the picture
    arrives as raw RGBA), for anything else FFmpeg can send to: a streaming
    service, a file.
  Up to two displays can be sent out at once. A change to a *Send out* setting
  (typing an address, say) takes effect once you have stopped changing it for a
  second. A stream that can't start or that stops (the device is busy, the
  address can't be reached) is reported in the status bar and is not retried
  until its settings are changed, except a *Streaming server* one: it starts
  again by itself after 2, 4, 8, 15 and then every 30 seconds, so a server that
  restarts or a network that drops during a show comes back without you.
  Stopping a stream waits a few seconds for FFmpeg to say goodbye to the server and
  then ends it (a Custom output that may be writing a file is given a minute), so a
  server that has stopped answering can't leave an FFmpeg running, or hold up
  the next start. On Windows every stream's FFmpeg also ends with NewQ, however NewQ ends.
- **Sub displays:** split a display into areas that each work like a display
  of their own, e.g. one projector covering two set pieces, or one LED
  processor input feeding several screens. Add one under *Sub displays* (or
  *Displays → Add sub display on*) and choose which display it is part of.
  Click *Edit area…* to see the whole display live with every area outlined:
  drag inside an area to move it, drag its corners to reshape it into any
  four-cornered shape (the area is its keystone), or type exact pixels.
  Everything is clipped to the area. Each monitor gets a single fullscreen
  window, however many displays and sub displays are on it.
- **Loops and slices:** set an in and out point on a video or audio cue and
  tick *Loop* to repeat just that slice, either forever or a set number of
  plays. Each pass is cut to an exact length and the next one is already
  decoding before the current one ends, so the join has no gap and sound and
  picture stay in step. With no out point, the loop runs from the in point to
  the end of the file.
  - **Several slices, as QLab's.** The waveform on the cue's *Time & loops* tab
    has three modes: *In / out*, *Slices* and *Envelope*. In *Slices*, click the
    waveform to put a slice marker there (or *Add at playhead* while the cue
    plays), drag one to move it, right-click one to take it away. The markers cut
    the part between the in and out points into slices, and each slice has its
    own play count under the waveform: once, a number of times, or *Until
    devamped*. So an intro plays once, a vamp goes round until it is devamped, and
    an outro plays once. The last slice's count is the cue's *Loop*. Each slice's
    count is written over it on the waveform (×1, ×3, loop).
  - **Devamp across slices.** A devamp (a Devamp control cue, `/cue/N/devamp`, MSC)
    acts on the slice playing: if it goes round, it finishes its pass and the cue moves
    on to the next slice; in the last slice it ends the cue, or with *Devamp plays on*
    goes on to the end of the file. A devamp while a slice that plays only once (an
    intro) is playing does nothing, and says so. The sound and picture are read a
    little ahead, so a devamp in the last second of a pass (for a film of under 8
    frames a second, its last 8 frames) leaves after the pass after it; every computer
    of a show network leaves after the same pass, one that got the devamp late or
    differently is put right, and a computer that joins later plays the slices the
    others are playing. A cue with no slice markers devamps exactly as before.
  - **Joins to the sample.** Going on from one slice to the next is the file
    itself (one decoder reads on through it); going round again starts the slice
    from its first sample, decoded ahead of time. Each pass is cut to its exact
    count of samples (and frames), counted from the cue's start, so nothing is lost
    or played twice at a join and nothing drifts, however long a vamp goes on.
    There is no crossfade at a join: as with a plain loop, put the markers where
    the sound allows a cut.
  - **Level envelope.** In *Envelope*, click the waveform to add a level point on
    the blue line (it doesn't change the sound until it is moved), drag a point in
    time and level (from silence to +12 dB), right-click one to take it away. The
    envelope is over the file's own time, so a slice that goes round has its part
    of the envelope each pass, and it is on top of the cue's level and fades. Video
    cues' sound has one too, and a cue needs no slices for it: a plain loop keeps
    its scrubbing and its devamp. It is applied as the sound is read, so a change to
    it is heard from the next start of the cue, not on what is playing. A loop of a
    file whose length isn't known (no out point) can't follow it, nor has an image
    sequence any sound: both are said at GO and on the waveform.
  - **Zoom and the playhead.** Ctrl + the wheel over the waveform (or + and −)
    zooms in about the pointer, *Fit* shows the whole file, and the slider under a
    zoomed waveform scrolls it. A white line shows where in the file a playing
    cue is. Each click, drag or right-click is one undo step.
  - Over OSC, QLab 5's `/cue/N/sliceMarkers`, `/cue/N/sliceMarker/I` (with
    `/time` and `/playCount`), `/cue/N/lastSlicePlayCount` and
    `/cue/N/lastSliceInfiniteLoop` are answered (a play count until devamped is
    -1); they can't be set over OSC yet.
- **Group cues:** a group holds other cues and is fired with one GO. *Start all
  together* fires every child at once (a child's pre-wait is its offset from the
  start, so a group is a small timeline, which the group's inspector draws: a bar for
  each child, with a line for where the group has got to while it plays; drag a bar
  to move that cue in time; its tracks open in the timeline editor, see
  *Timelines* below); *Play in order* fires each child when
  the one before it finishes; *Start first and enter* and *Start one at random*
  are below (*Group modes*). The group is running until all of its children
  have finished, so auto-follow after a group waits for the last child, and
  stopping or fading a group (or a Fade/Stop cue aimed at it) stops or fades its
  children. The playhead moves over a whole group at a time (but into a *Start
  first and enter* group), and groups can be
  collapsed in the cue list. Adding a cue while a group is selected puts it
  inside; *Wrap in group*, *Move into group* and *Move out of group* (cue
  menu or right-click) move cues in and out, and Ctrl+↑/↓ moves a cue within or
  out of its group. Groups don't nest. In a *Play in order* group, a picture or
  video that crossfades in starts that many seconds before the one before it ends,
  and the two fade across each other (the earlier one doesn't fade to black
  first); with a cut, a fade-in or a dip it follows the old way, after the one
  before it. This is for pictures and videos on the same display and layer; a
  sound, or a picture on another layer, still fades out by itself, and a child
  with a pre-wait of its own comes in after the one before it. The group keeps
  its timing: a picture (or text, a shape, a camera) that starts early to
  crossfade is held that much longer, so it ends when it would have. A video
  can't play past its end, so each crossfade into a video makes the group that
  much shorter (the length the cue list shows counts it). In a *Start
  all together* group, the cues that start with it share the display without
  replacing each other; one with a pre-wait comes in later by itself and replaces
  what is on its layer, as any cue does, and so does a child you fire on its own
  while the group plays. (In a show from before layers were kept apart, see
  *Layers* below, they replace each other as they used to.)
- **Group modes** (the group's inspector, *Mode*; the cue list says the mode beside the
  group, and for a random or shuffled group which child plays next):
  - *Start all together* and *Play in order*, as above.
  - *Play in order* with **Loop**: after the last child it starts again from the first,
    until it is stopped (Stop, a fade-out, *Stop all*). A pass counts each child's whole
    time and the pre-wait of each that started; one under a tenth of a second in all
    (only memos or sends with no pre-wait, or files that can't start) stops the loop
    after that pass, and it says so.
  - *Play in order* with **Shuffle**: the children play in a new order each time the group
    starts, and each time a loop goes round; the same child never plays twice in a row,
    across a loop's join too. A crossfade into the next child follows the shuffled order.
  - **Start first and enter** (as QLab's): GO starts the first child and the playhead goes
    into the group, onto the next child; each GO then starts the next one (a child's
    auto-continue and auto-follow lead on to the next child, as in the list), and after
    the last child the playhead leaves the group. Clicking a child puts the playhead on it,
    and Next/Previous step through the children; a collapsed group's row shows the playhead
    while it is on a hidden child. The group's own Continue isn't followed (greyed in the
    inspector): its children's are. An empty (or all disarmed) one starts nothing, and what
    led to it stops there.
  - **Start one at random**: each time the group is started, one child, picked at random;
    tick **Don't repeat until all have played** to have every child once before any again
    (never the same twice in a row). Without it a child can come up twice running.
  - In a show network every computer plays the same child: the choices come from a
    random seed and a count per group that the primary shares with its computers, so a
    follower picks as the primary does (one that joins or restarts takes them from the
    primary within a heartbeat or two). NewQ makes a new seed each time it starts, so the
    order isn't the same every night. Auditioning a group and Test Mode draw on their own:
    the show's next pick is unchanged. QLab's OSC `/cue/{n}/mode` answers 1 (enter), 3
    (all together), 4 (random) or 6 (in order), and `/cue/{n}/playlist/doLoop` and
    `doShuffle` (and `playlistLoop`, `playlistShuffle`) a playlist's Loop and Shuffle.
  - A cue template for groups keeps its mode and these ticks; *Paste properties* doesn't
    paste them (they are the group's Basics). An older NewQ plays a looping or shuffled
    playlist once, in order, and drops the ticks if it saves the show; a group in
    a mode it doesn't know (enter, random, or a later NewQ's) is kept as written and not
    played there.
- **Selecting and dragging cues:** Ctrl-click (Cmd on a Mac) adds a cue to the
  selection or takes it out, and Shift-click takes every row from the selected one
  to the one clicked. Delete, Duplicate, Ctrl+↑/↓ and arm/disarm then work on all
  of them (a group counts with its children). Drag a cue, or the whole selection by
  any one of it, to move it: a line shows where it will land, before or after a row,
  and dropping on the middle of a group puts it inside at the end (a child dropped
  by another child joins that group; a group can't go into one). The list scrolls
  when you drag near its top or bottom. Rows can't be dragged in show mode or while
  the Find box is filtering the list. Right-click one of the selected cues (the
  selection stays) and choose *Group the N selected cues* to wrap them in one new
  group where the first one is, or *Move N cues into group* to put them in a group
  that exists. A group among them is left out, and one that was inside another
  group comes out of it.
- **Shapes:** *Cue ▸ Add ▸ Shape* draws a solid **square, rectangle, circle,
  oval or star** in the middle of a display, in a colour you pick (the colour's
  opacity makes it see-through). A square, circle or star has one size and a
  rectangle or oval a width and a height, all as a share of the display's
  height; a star has 3 to 12 points. It plays like an image cue, with the same
  display, layer, transition, fades, hold time and geometry (move and scale it
  there), and the edges are smooth.
- **The inspector, in tabs.** A cue's settings are in tabs, as QLab has them: *Basics*
  (number, name, armed, colour, notes, and what the cue plays or aims at, with its file's
  facts), a text's *Style* (font, size, colour, outline, spacing, box, alignment),
  *Triggers* (pre-wait, continue, on the cart, hotkey, MIDI note, timecode and
  time of day), *Time & loops* (transition, fades, in and out or how long, loops, speed),
  *Levels* (volume, audio output, bus, channels, matrix), *Geometry* (display, layer,
  fit, opacity, position, scale, rotation, crop, animation) and *Effects* (the picture's
  and the sound's, colour and key). A kind shows only the tabs it has: a sound has no
  Geometry, a picture no Levels, a wait only Basics and Triggers. Above the tabs the
  cue's icon, number · name and its *Fire*, *Audition*, *Fade out* and *Stop* stay in
  sight. The tab you pick is kept for that kind of cue while NewQ runs (a kind without
  it shows Basics), and a tab longer than the pane scrolls, with its bar in sight. After
  a click in the inspector, Ctrl+1 to Ctrl+6 (Cmd on a Mac) pick its tabs. The same in
  both interfaces.
- **Cue templates:** *Settings ▸ Show ▸ Cue templates* (saved in the show). Pick a
  kind, press *Make a template* and set what new cues of that kind should start with,
  in the same tabs (fades, layer, display, levels, geometry, effects, pre-wait,
  continue, colour, notes…); *Reset to NewQ's defaults* forgets it. Or right-click a
  cue ▸ *Make this cue the template for its kind*. A new cue keeps its own number,
  name, file and target (a video or sound its in and out, a shader its file and numbers,
  a camera or sound input its device, a group its timeline, a text what it shows: a
  clock stays a clock, a plain text a plain text, with the template's look), and never
  takes a hotkey, MIDI note or time from it; a clip's place on a timeline is no
  template's pre-wait. Test Mode's own cues, new timelines, slide shows and *Wrap in
  group* are made without templates.
  A display, audio output or bus that is gone since is left as the new cue had it.
- **Copy and Paste properties:** right-click a cue ▸ *Copy properties* (or
  Ctrl+Alt+C, Cmd+Option+C on a Mac, or the *Edit* menu), select one or more cues,
  then *Paste properties…* (Ctrl+Alt+V). A small dialog lists what can be pasted onto
  them — a text's *Style*, *Triggers*, *Time & loops*, *Levels*, *Geometry*, *Effects*,
  *Colour* and *Notes* — ticked as you left them last time. Each cue takes what makes sense for it:
  a video's geometry goes onto a picture but not onto a sound, its sound effects onto a
  sound but not onto a picture, an out point only onto the same kind of cue. Hotkeys,
  MIDI notes and times are never pasted, nor a clip's or slide's place as a pre-wait;
  from another show a cue keeps its own display, outputs, bus and channels. One paste is
  one step to undo. While the dialog is open, Esc closes it (it doesn't fade anything
  out) and nothing acts on the cues behind it, while GO, Space, P and hotkeys still
  run the show; show mode closes it. The copy is kept when
  you open another show, to paste into it.
- **Content variants (one show, several versions):** a touring show's subtitles and
  announcements in English, French or German; a sponsor reel per session; a day and a night
  version of the backgrounds; low-resolution rehearsal files and the full show files. Make a
  *variant set* in *Settings ▸ Show ▸ Variants* (rename it, say *Language*, and its choices
  *English*, *French*, *German*; *+ Choice* adds one, *✕* takes one out, *Remove set* the whole
  set). Then on a video, sound, still or text cue's *Basics* tab, *Variants ▸ Follows* picks the
  set, and each choice gets its own file (*Choose…*) or, for a text, its own words; a choice
  given nothing plays the cue's own file or words. A cue follows at most one set (a cue
  following two would need a file for every pair of choices). Each set has one choice *in use*,
  saved with the show, switched in one place: the chooser at the right of the top bar (in Show
  mode too), the set's buttons in Settings, a *Set variant* control cue (*Do ▸ Set variant*,
  then the set and the choice: it switches before the cue it continues into starts), OSC
  `/newq/variant/<set> <choice>` (or `/newq/variant/<set>/<choice>`): a set or choice is named
  as written (any case). Over OSC the surest way to say a choice by its place is a whole-number
  argument (`/newq/variant/Language 2`: always the second, whatever the choices are called); a
  plain number written as text is a place only when nothing is called that. Two sets, or two
  choices of a set, can't have the same name. And the web remote's buttons. A switch is saved
  with the show but is no step to undo, like moving the playhead: Undo and Redo leave the
  choice in use alone. **A cue playing when the choice
  changes plays on with what it started with**: nothing on stage changes by itself; the next
  time the cue starts it plays the new choice. The cue list puts the choice in use beside a
  cue's name and marks the cue missing when that choice's file is missing. Every alternative
  file is the show's media: it travels to the display computers (the choice in use first), and
  the Media manager lists, finds and collects it. On a show network a switch is done on every
  computer at the same moment, in order with the GOs around it, so a GO right after a switch
  plays the new choice everywhere. Alternative files and words are each cue's own: they are
  never part of a cue template, pasted as properties, or copied to other cues edited together;
  a cue pasted into another show leaves them behind. An image sequence, a clock and a timer
  don't vary. Test Mode plays its own show, so it never changes the choice in use.
- **Editing several cues at once:** pick cues (Ctrl-click or Shift-click) and
  change a setting in the inspector: it is changed in all of them, whatever it
  is (duration, pre-wait, fades, layer, transition, volume, effects, arm…). A
  setting a cue does not have is skipped there, so a fade time reaches the
  videos and pictures and passes a wait by. Names, numbers, notes, hotkeys, files
  and text are each cue's own and never copied. A cue's position, colour
  correction or motion that is not set is the default: changing one number of it
  changes only that number in the others, not their own settings. A list (effects,
  audio routing) changes item by item, and only where the others have the same
  item. The playback settings reach text, shape and camera cues as well as videos,
  pictures and sounds.
- **Text cues:** titles, surtitles and lower-thirds. Type the text (several
  lines are fine), then set its size (a share of the display's height), colour,
  alignment, where it sits (top, middle or bottom) and where it wraps. It's
  drawn at the display's own resolution and then plays like an image cue, so it
  gets the same transitions, fades, layers, hold time and geometry, and a Fade
  or Stop cue can target it. Editing a text cue on screen redraws it.
- **Fonts and styled text:** a text cue's *Style* tab sets its font, size,
  colour, bold and italic, a shadow, an outline (colour and thickness), the
  spacing of letters and of lines, a box behind the words (colour, opacity and
  room round them), alignment and wrap. *Font* lists the families installed on
  this computer (type to search), *Style* the faces it has (Light, Bold
  Italic…); or *Add a font file…* (.ttf, .otf or .ttc) to the cue: it is part
  of the show's media, so it travels to display computers with the other files,
  is listed, collected and relinked by the Media manager, and found missing
  like any file. Without either, the text is in NewQ's own font (a light
  weight: bold and italic are drawn by thickening and slanting it). A font a
  computer hasn't is never a blank: the text is drawn in NewQ's own font there,
  and the inspector and the status bar say which font is missing. To style some
  of the words, select them in the text box on *Basics* and use the toolbar
  over it: **B**, *I*, a colour and a size (a share of the cue's own size);
  *Plain* takes the styles off. With nothing selected, B, I and the colour are
  the whole text's. The words keep their styles as you type round them. A clock
  or timer is drawn all in the cue's own style. *Paste properties* has a
  *Style* group (a text's look onto other texts, never their words), and a text
  cue's template keeps its look and font file. A show saved before this draws
  exactly as it did.
- **Clock and speaker timer cues:** *Cue ▸ Add ▸ Clock* and *Timer*
  make a text cue that shows the time instead of typed words (or pick *Shows*
  in any text cue). A clock shows this computer's time, 24-hour or AM/PM, with
  or without seconds. A timer counts down from a length you set (or up, with an
  optional limit): a countdown reads its full length when it starts, turns
  amber when the time you choose is left, turns red at zero and then counts
  the overrun as `-0:12`. Put other words round it with `{time}` (`Left:
  {time}`). They're redrawn as the time changes and otherwise behave like any
  text cue: send them to a speaker's display or a sub display, fade them, stop
  them with a Stop cue. A timer runs on show time, so Pause holds it.
- **Send cues (OSC and MIDI out):** a cue that sends a message when it
  fires, so one GO can also start the lights and sound. *OSC* goes to an
  address and port over UDP, with an OSC address and arguments (`1 0.5
  "some text"`: whole numbers go as integers, other numbers as floats, the
  rest as text). *MIDI* goes to one of the MIDI outputs: note on or off,
  control change, program change, or MIDI Show Control (GO, STOP, RESUME,
  LOAD or ALL OFF, with a cue number, to all devices). A send cue takes no
  time, so Auto-continue and Auto-follow work as for a Stop cue, and ▶ Fire
  tries it. Sending happens on its own thread, so a slow name lookup or a
  missing device can't stall the show; problems are shown in the status bar.
  What NewQ sends is what its own OSC and MIDI listeners understand, so two
  copies of NewQ can run each other. An IP address is safer than a name.
  Two more kinds of send cue reach equipment on the network:
  - *Projector* speaks **PJLink** (class 1, TCP port 4352, which most
    projectors from Epson, NEC, Panasonic, Sony, Barco, Optoma and others
    offer once it is switched on in their network settings): power on or off,
    shutter closed or open (PJLink's "video mute"; the lamp stays on), and
    select input. If the projector has a PJLink password, enter it; it is saved
    in the show file as typed. NewQ checks the projector's answer, so a refusal
    (it won't take power commands while warming up or cooling down) or a wrong
    password shows in the status bar rather than passing silently. Each
    projector is talked to on a thread of its own, in order, so one that has
    been switched off can't hold up the others.
  - *TCP / UDP* sends text or bytes you type to any host and port, for gear
    with its own control protocol (many projectors, matrix switchers, relay
    boxes). Escapes: `\r` `\n` `\t` `\0`, `\xNN` for a byte in hex, and `\\` for a
    backslash, so a command framed with STX and ETX is `\x02PON\x03`. TCP
    connects, sends and hangs up and doesn't read a reply; UDP is one packet.
    Look up the exact bytes in the device's manual: NewQ can't know them.
- **Camera cues:** show a live camera or capture card (HDMI/SDI/USB) as a
  layer. Pick the device and the mode to ask of it (size and frame rate, which
  the device must support), then set the display, layer, transition, fades and
  geometry as for a video cue. A camera cue runs until stopped, or for the time
  in *Run for*; a Fade or Stop cue can target it. The camera is opened as soon
  as the cue is next in line, so GO is instant, and only the newest picture is
  kept, so it stays live rather than lagging. One cue at a time can use a given
  camera. *NewQ test
  pattern* in the list is a moving picture (with a 440 Hz tone for its sound)
  for trying the cue without a camera.
  **Sound from a camera or an NDI source:** tick *Play its sound* (off unless
  ticked, so older shows play as before) and the cue gets a *Volume*, *Audio
  output* and *Channels* like a video, faded, paused and stopped with the
  picture, with its sound effects. An NDI source's sound and a Blackmagic
  card's embedded sound come with the picture, from the same process; any
  other camera's comes from a sound input of this computer chosen under *Sound
  from* (a USB capture device's own sound card, a webcam's microphone, or the
  system default), with its first channel. Lip sync: the sound is played as it
  comes in and never waits more than about a tenth of a second (more is
  dropped, back down to 40 ms), and the picture shows the newest frame; a
  source whose clock runs a little fast loses a moment of sound now and then,
  one that runs slow leaves short gaps, and neither drifts away from its
  picture. What the capture card or the network delays either by is not
  corrected. A screen being captured has no sound here (use a *Live audio*
  cue). On a show network each computer opens the camera itself and plays the
  sound only where the cue's audio output plays. Tried only with the test
  pattern and a stand-in for NDI: no real camera, card or NDI source.
  **Deinterlace** (video cues and camera cues: *Automatic*, *Off*, *On*): an
  interlaced picture (1080i or 576i from a broadcast camera or a tape) shows
  combed edges on anything that moves. *Automatic* makes it whole when the
  source says it is interlaced: a file whose stream has a field order, a
  Blackmagic card asked for an interlaced mode (*Hi50*, *pal* …); a
  progressive picture is decoded exactly as before. *On* always does (a source
  that is interlaced and doesn't say so), *Off* never. For an NDI source
  *Automatic* is *Off*: NDI's own "interleaved" flag is what many senders send
  for any picture, so set *On* for an interlaced NDI source.
  Files and cameras use FFmpeg's `bwdif` (or `yadif` where it is missing), one
  picture a frame at the frame rate; an NDI source uses NewQ's own line
  doubling (less sharp than `bwdif`). A camera left on Automatic that isn't a
  Blackmagic card with an interlaced mode chosen isn't known to be interlaced
  before it opens: set it to *On*. Hap files go to the graphics card as they
  are and aren't deinterlaced.
  Cameras are reached through FFmpeg (Video4Linux2 on Linux, DirectShow on
  Windows, AVFoundation on macOS, where the first use asks for camera
  permission). Cameras can't be tested in NewQ's automated tests, only the
  built-in test pattern; please report any device that doesn't work.
  **Capture cards:** a card's top modes (4K, or 60 frames a second) are often
  offered in only some formats, so a camera cue has a *Format* (Automatic,
  NV12, YUY2, UYVY, Motion-JPEG, H.264): if a mode won't open, try another, or
  press *Modes…* to ask the device what it offers (sizes, frame rates and
  formats; Video4Linux gives no frame rates) and click one to set the cue to it.
  Pictures are scaled down to the size of the display they go to, so a 4K card
  on a 1080p display doesn't send 4K frames to the screen (FFmpeg still has
  to take in and scale the 4K picture, which is heavy: 4K at 60 is more than
  a laptop may manage). On a Mac only the raw formats can be asked for. The
  Elgato Game Capture 4K S is a standard (UVC) capture device, and the Neo and
  4K X should be too; none of these has been tried with the cards themselves.
  **Blackmagic UltraStudio and DeckLink cards** aren't standard cameras: they
  are reached through Blackmagic's DeckLink interface, which FFmpeg reads with
  its `decklink` input. NewQ's own FFmpeg doesn't have it (Blackmagic's SDK
  terms don't let it be shipped), so these cards only appear in the camera
  list, as *Blackmagic · name*, when the FFmpeg in use was built with
  `--enable-decklink` (you need Blackmagic's SDK to build one) and Blackmagic's
  Desktop Video is installed. Put that FFmpeg and its `ffprobe` in a folder and
  set `NEWQ_FFMPEG_DIR` to it before starting NewQ. A DeckLink card is asked
  for its mode by name (*Modes…* lists them, and the size and rate follow the
  one you pick) or left to detect what it is sent; the format setting doesn't
  apply. An interlaced mode is deinterlaced (*Deinterlace*, above), and *Play
  its sound* plays the card's embedded sound. All of
  this is written from FFmpeg's documented output and has not been tried with a
  card.
- **Shader cues** (*Cue ▸ Add ▸ Shader*): a picture made by a WGSL shader
  (WebGPU's shading language; GLSL and ISF shaders aren't read), shown as a
  layer like a video, with display, layer, fit, opacity, fades, geometry,
  colour, effects and *Hold for* as for any picture. The shader is a `.wgsl`
  file chosen with *Browse…*, kept beside the show: it goes to the other
  computers of a show network, and the Media manager finds it missing, relinks
  it and copies it with the show's media. It is read again each time the cue
  starts, so it can be edited in any editor between runs. The file must have
  `fn shade(uv: vec2<f32>) -> vec4<f32>`, which gives the colour (red, green,
  blue, alpha, 0 to 1, not premultiplied) at `uv` (0 to 1 across and down from
  the top left). NewQ gives it `newq.time` (the cue's time in seconds, at the
  cue's *Speed*), `newq.speed` and `newq.resolution` (the picture's size in
  pixels, its display's). A comment line `// @param glow float 0.5 0 1` (a
  number: its default, lowest and highest) or `// @param tint color 1 0.5 0 1`
  makes a parameter, read in the shader as `param_glow()` or `param_tint()`,
  set on the cue's page with a slider or a colour (↺ gives back the file's
  own) and moved by a fade cue that targets the cue (its *Shader parameters*
  ticks), at most eight. An example:

  ```wgsl
  // @param glow float 0.5 0 1
  // @param tint color 0.2 0.6 1 1
  fn shade(uv: vec2<f32>) -> vec4<f32> {
      let wave = 0.5 + 0.5 * sin(uv.x * 6.0 + newq.time) * cos(uv.y * 4.0 - newq.time * 0.7);
      return vec4<f32>(param_tint().rgb * (wave * param_glow() + 0.2), 1.0);
  }
  ```

  A shader with a mistake says so on its page in words, with its line (*⚠ It
  doesn't compile: line 7: …*), and in the status bar when it plays; it draws
  nothing and never stops the outputs: it is checked and compiled, and its
  pictures drawn, on a thread of its own, and its previews give way to the
  displays as every preview does. A shader that loops for ever still holds up
  the graphics card itself (the system resets the card after a couple of
  seconds), as it would in any program. On a show network each computer draws
  it from its own copy of the file at the cue's own time. Tried on a software
  graphics card only.
- **Web remote:** tick *Serve the web remote* on the *Web remote* page of the settings and a phone or
  tablet on the same network can open the address shown (`http://<this
  computer>:8080`) to run the show from a browser: a big GO, Stop All, Pause,
  Prev and Next, and a line for every cue with its status and a Fire or Stop
  button; the playhead and what is playing follow the show, and it shows the
  timecode when MIDI Time Code is running. It needs no app on the phone.
  Set a PIN to ask for one (the page prompts for it and remembers it); the PIN
  is kept in the show file. Anyone on your network who can reach the port,
  and has the PIN if there is one, can run the show, so use a PIN on a shared
  network. Changes need a header that a web page on another site can't send,
  and a link can't press GO, since only POST does anything. A web page that
  points its own domain at this computer is turned away too: the remote only
  answers requests sent to an IP address, a name with no dots or a `.local`
  name, so use the address NewQ shows (or `<computer>.local`). Five wrong
  PINs from one address shut it out for a minute, and at most 64 connections
  are served at once. It is off unless the show turns it on. Other programs can use the same endpoints:
  `GET /api/state` for the state as JSON, and `POST /api/go`, `/api/panic`,
  `/api/stop_all`, `/api/pause`, `/api/resume`, `/api/next`, `/api/previous`
  and `/api/cue/<number>/fire|go|select|stop|fade`, with `X-NewQ: 1` (and
  `X-Pin` if set). Each timeline list, and a timeline group while it plays, has a
  card of its own under the GO button: its name, clock and length, what it is
  doing ("Running", "Paused · GO continues", "Looping · GO finishes this pass",
  "Stopping · fading out", "At its end"), Run, Pause and Stop buttons (Stop fades
  out over 3 s, as a Stop cue does), *Leave loop* while it loops, and a button for
  each marker that jumps there; the line above GO says what GO will do, and that it
  does nothing while a timeline list runs. Programs can use
  `POST /api/timeline/<timeline>/run|go|pause|resume|stop|hardstop|leave_loop` and
  `…/jump/<seconds or marker>` (also `…/run/<place>` and `…/stop/<fade seconds>`),
  where the timeline is a timeline list's name, a timeline group's cue number, or
  the `ref` the state gives each one (`list:<id>`, `#<cue id>`; `cue_id:<id>` works
  too), as over OSC. A show with variant sets has a row of buttons per set, the choice in
  use lit; programs can use `POST /api/variant/<set>/<choice>` (names, `#n` for the n-th, or `@<id>`, which the page itself uses so a set taken out
  between a look and a click switches nothing else).
- **Hotkeys, MIDI notes and the cart:** give a cue its own key in its
  inspector (click *Hotkey*, then press a letter, digit or F-key; P and A are
  taken by the transport). Pressing the key fires just that cue, like the
  *Fire* button, and leaves the playhead where it is. A key fires one cue:
  giving it to another cue moves it. A *MIDI note* does the same from a
  note-on (with MIDI control on); a note with no cue bound to it still fires
  the cue whose number is the note, as before. Tick *On cart* for the cues you
  want as buttons, then *Window ▸ Cart* for a grid of them (a pane in the classic
  interface, along the foot of the Operator view in the new one): click to fire,
  right-click to stop or fade out. Buttons show the hotkey, fill as the cue
  plays, and have a green dot when preloaded. Hotkeys work in the output windows
  too, and don't fire while you're typing in a text box. Copies of a cue don't inherit its hotkey or note.
- **Colour and chroma key:** under *Colour and key* in a visual cue's
  inspector, adjust brightness, contrast, saturation and hue, and optionally
  make a colour clear (a green or blue screen) so whatever is under the cue
  shows through. The key measures distance on the chroma plane, so lighter and
  darker shades of the screen colour go too; *Tolerance* is how far from the
  screen colour is fully clear, *Softness* a fading edge beyond it, and *Spill*
  pulls the screen colour's tint out of what is kept (hair and edges). The
  order is key first, then the colour adjustments, then opacity. Edits apply
  live while the cue plays, and work on video, images, text and cameras.
  Adjustments are made in the same gamma space as the fades, like a hardware
  mixer, not in linear light.
- **Per-cue geometry:** on the *Geometry* tab of a visual cue's inspector, move,
  scale (or mirror, with a negative scale), rotate and crop the picture on its
  display. Position is a share of the display's size, rotation is clockwise about
  the middle of the picture, and edits apply live while the cue plays. Parts
  that leave the display are clipped. Two videos can share one display this way,
  without sub displays.
- **Arranging pictures on the preview:** select a video, image, text, shape,
  shader or camera cue and its picture gets an outline with eight handles, a
  centre and a rotate handle in the Preview (the classic Preview pane, and the new
  interface's Editor picture and Operator view), on every display it is on. It
  is there whether the cue plays or not: a cue that isn't up is a dashed ghost
  of where it will be. Drag inside to move it; drag a corner to scale it keeping
  its shape (hold Shift to stretch it freely); drag an edge to scale one way;
  hold Alt (Option on a Mac) on a handle to crop that side instead; drag the
  round handle above it to turn it (Shift: 15° steps). Pictures snap to the
  display's edges and centre lines and to the other pictures up there, within
  about 8 points, with a thin line showing what they met; hold Ctrl (Cmd) to
  place freely. While you drag, a readout says where the picture is in display
  pixels (X, Y, W, H, its turn and its crop). Click a picture to select its cue
  (the top one where they overlap; a click on nothing keeps the selection).
  After a click in a preview the arrow keys move the selected pictures 1
  display pixel (10 with Shift). Each drag is one step to undo, and a playing
  cue follows as you drag, as an edit in the inspector does. The mouse wheel
  zooms the preview about the pointer; once zoomed in, a middle-button drag or a
  drag on nothing pans it, and F, *Fit* or a double-click on the zoom readout
  fits the display again; the zoom is this computer's, per preview, and isn't
  saved. Space is always GO, wherever the pointer is. In Show mode there are no
  handles and no zoom.
  A display with a mesh warp shows no handles (they wouldn't lie on its bent
  picture); a corner-pinned one does, on the pinned picture. A cue whose
  position, scale or turn has keyframes is arranged by its steady values (the
  keyframes lead while it plays, and the readout says so).
- **Blend modes and masks:** the *Blend and mask* section of the *Effects* tab of
  any cue with a picture (video, image, text, shape, camera, NDI, stream, shader,
  slides).
  - **Blend mode:** how the picture meets everything under it on its display, in
    layer order. *Normal* (as before), *Add* (its light added: flares, sparks,
    anything on black), *Subtract*, *Multiply* (darkens by its colour, white
    leaves what is under it: shadows, gobos), *Screen* (lightens by its colour,
    black leaves it: like two projectors on one screen), *Overlay*, *Lighten*,
    *Darken* and *Difference*. Opacity, fade-ins, fade-outs and crossfades work
    with every mode: a Multiply fading in darkens a little more each frame, an
    Add brings its light in. The sums are on the picture as the display shows it
    (sRGB values, as Photoshop, After Effects and QLab blend by default), and a
    16-bit display gives the same picture as an 8-bit one, only smoother.
  - **Shape mask:** tick *Shape mask* for a rectangle or ellipse the picture shows
    through, with its middle, size and *Soft edge* (a feather as wide across as
    down), and *Invert* to show the picture outside it instead. The mask is in the
    picture's own frame: it moves, scales, turns and crops with the picture,
    keyframes and all. With the cue selected, the preview draws the mask's
    outline dashed with two handles: drag the round one to move the mask, the
    square one to size it.
  - **Mask picture:** a still picture file (PNG or JPEG) stretched over the cue's
    picture: where it is white the cue shows, where it is black it doesn't (or
    choose *Alpha*: opaque shows, see-through hides); *Invert* swaps them. The
    file is show media like any cue's file: it is copied to the other computers of
    a show network, the Media manager lists it, finds it when it is missing and
    copies it with *Copy all media into a folder*. It is read with the cue's preload,
    so the cue is masked from its first frame; until it is read, nothing of the cue
    shows (inverted or not), never all of it. On a display computer that hasn't got
    it yet, the same *Media transferring* card a missing file shows stands in the
    cue's place, the cue list marks the cue, and the masked picture replaces the
    card once the file is there. A file that can't be read is said once and tried
    again; a file changed on disk is read again.
  - **Track matte:** choose *Another cue (track matte)* and a cue: that cue's
    picture, where it is on the same display, masks this one (by its light or
    alpha, as above, and at its opacity, so fading the matte cue fades the reveal),
    and is not drawn itself while it does. A moving video makes a moving mask. If
    the matte cue isn't playing on that display, nothing of this cue shows (all of
    it, inverted). The matte's own colour, chroma key, effects and masks aren't used: its
    picture, placement and opacity are.
    The chooser never offers a cue whose chain of mattes leads back to this one,
    and a paste never closes such a ring (from a hand-edited file, the cues of a
    ring are drawn plain, without their mattes, and GO says so). A cue whose matte cue was deleted shows
    nothing, is marked *no track matte* in the cue list, and GO says so.
  - A cue in Normal with no mask is drawn exactly as before, at the same cost. A
    masked cue costs a little more where it is drawn; each blended cue costs one
    copy of its display's picture a frame (a blended cue reads what is under it).
    Blend modes and masks show on the displays, the previews, the 3D stage's
    screens, mapped projectors and streams alike, and every computer of a show
    network draws them the same. They are pasted with *Effects* in *Paste
    properties* (a track matte only within one show) and kept in cue templates
    (with a mask picture's file; never a track matte). A show from an older NewQ
    opens unchanged; a newer NewQ's blend mode or mask kind is kept and drawn
    here as Normal or as no mask.
  - Not yet: keyframing a mask (it follows the picture's own keyframes), a mask
    on a sub display or a display as a whole.
- **Remote control (OSC and MIDI):** turn these on on the *OSC* and *MIDI* pages of
  the settings; they are saved in the show. Both are off until you
  enable them, because anyone who can reach the OSC port on your network can
  drive the show. Cues are named by their cue number.
  - *OSC over UDP and TCP* (port 53000 by default; TCP framed with SLIP, as QLab's), in the shape of QLab's so the
    Companion and Stream Deck modules for it can drive NewQ: `/go`, `/panic`,
    `/stop`, `/pause`, `/resume`, `/reset` (stop everything and put the
    playhead back at the top), `/playhead/next`, `/playhead/previous`,
    `/playhead/<number>` (or `/select/…`), and `/cue/<number>/…` with `start`
    (fire it, playhead unchanged), `go` (select it and GO), `select`, `load`
    (get it ready), `stop` (or `hardStop`, `panic`), `fade` (fade out with its
    own time), `pause`, `resume`, `reset`, `devamp`, `arm`, `disarm`, and `armed`
    with 1 or 0 as its argument. Where a cue number goes you can say
    `selected`, `playhead` or `active` (every cue playing), or use
    `/cue_id/<id>/…` with a cue's own id. A `/workspace/<id>` in front is
    accepted and ignored. Bundles work. NewQ answers and keeps controllers up to
    date as QLab does: see *OSC for Companion and Stream Deck* below.
  - *OSC for Companion and Stream Deck* (*Settings ▸ OSC ▸ Companion and Stream
    Deck*). In Bitfocus Companion add the **Figure 53 QLab** module ("QLab
    Advance"), give it this computer's address and port 53000, and leave TCP on
    (its default) for buttons that show what is playing; NewQ asks for no
    passcode. NewQ replies to whoever asked (the address and port a UDP message
    came from, or its TCP connection) on `/reply/<the address asked>` with QLab's
    JSON: `{"workspace_id", "address", "status": "ok" | "error", "data"}`. The open
    show is the one workspace; its id stays the same while the show is the same
    file. (QLab 5's documentation says `/connect` answers `ok`; NewQ answers `ok:`,
    which Companion's module takes as connected and which still starts with
    `ok`. `/udpReplyPort` and `/workspaces`' `udpReplyPort` say the port this
    client's replies go to: the one it sent from, where Companion listens, 53001.)

    | Address | Answer (`data`) |
    |---|---|
    | `/workspaces` | the open show: `uniqueID`, `displayName`, `version`, `port` |
    | `/version` | `5 (NewQ <version>)`: the QLab dialect it speaks, then its own |
    | `/connect` | `ok` (no passcode) |
    | `/cueLists` | each cue list (`uniqueID` `L<id>`, `type` "Cue List") with its cues, a group's inside it |
    | `/runningCues`, `/runningOrPausedCues`, `/selectedCues` | those cues |
    | `/playheadID`, `/cue_id/L<list>/playheadID` | the uniqueID of the cue at the playhead, or `none` |
    | `/cue/<n>/<key>` (no argument) | that property: `name`, `number`, `notes`, `type`, `colorName`, `flagged`, `isChildFlagged` (a group's or a list's), `armed`, `isRunning`, `isPaused`, `isBroken`, `duration`, `actionElapsed`, `percentActionElapsed`, `preWait`, `continueMode`, `parent`, `uniqueID`, `sliderLevel/0`, `opacity`, `translation`, `scale` and the rest of QLab's usual keys |
    | `/cue/<n>/valuesForKeys ["number","isRunning",…]` | those properties at once (`/cue/active/…`: each cue playing) |
    | `/cue/<n>/children` | a group's (or `/cue_id/L<list>/…` a list's) cues |
    | `/updates 1` / `/updates 0` | start or stop being told of changes |
    | `/thump` | `thump`: a heartbeat |
    | `/alwaysReply 1` | from now on actions (`/go`) and sets are answered too; otherwise, as in QLab, only questions are |

    A client that asked `/updates 1` is sent, at most four times a second and only
    when something changed: `/update/workspace/<id>/cueList/L<list>/playbackPosition
    <cue id>` (the playhead moved), `/update/workspace/<id>/cue_id/<cue id>` (a cue
    started, stopped, paused, or was changed: ask it what it is now),
    `/update/workspace/<id>/cue_id/L<list>` (a list's cues were added, removed or
    moved), and `/update/workspace/<id>/dashboard` (paused, the selection, Show
    mode). A UDP client that sends nothing for 61 seconds is forgotten (send
    `/thump` now and then); a TCP client is told until it closes. At most 32
    clients that asked for updates or every reply are remembered (a sender of
    one-off commands isn't), and 16 TCP connections served at once; a TCP
    connection silent for five minutes that didn't ask for updates is closed.
    When more arrives at once than the show can take, the rest is dropped and
    the OSC page says how many. `/cue_id/L<list>/go`
    works that cue list, and `/togglePause` pauses or goes on. (Tried against
    loopback sockets and the Companion QLab module's source, not a running
    Companion or Stream Deck.)
  - *Cue values from outside*: a fader or dial moves a cue's value while it
    plays: `/cue/<n>/sliderLevel/0 <dB>` (or NewQ's `/cue/<n>/level <dB>`),
    `/cue/<n>/opacity <0 to 1>`, `/cue/<n>/translation <x> <y>` (or
    `translationX`, `translationY`), `/cue/<n>/scale <n>` (or `<x> <y>`, `scaleX`,
    `scaleY`). Position is NewQ's: a fraction of the display's width and height
    from its centre (0.5 is half a display right), not QLab's pixels; scale 1 is as
    fitted. Add `/+` or `/-` to the address to add or take away (`/cue/3/opacity/+
    0.05`), as an encoder dial sends. As in QLab, the value changes the cue itself
    (saved with the show, and a burst of moves is one step to undo), and every
    playing instance of it glides there in 50 ms, so a fader moved in steps makes
    no zipper noise and no jumps. In Show mode the cue is left as it was and the
    playing cue alone takes the value, until it ends (a cue that isn't playing
    then answers with an error, as does one fading out). Against fades: a value
    sent during a fade (a fade-in, a fade cue) makes the fade end where the fader
    is; one sent after a fade cue moves what the fade left; a later fade cue
    moves the value again. While the show is paused a glide waits with it. A
    value that can't be set is said once in the status bar, not at every move. In
    a show network the primary alone listens, and tells the other computers up to
    30 times a second (and in every heartbeat): each glides to the value by its
    own clock, a computer that joins late has it too, and a fader's sweep never
    makes a display computer put its pictures "right" (in Show mode as well as
    out of it; out of it the cue's change also arrives as any edit does, and the
    value is told until every computer has it).
  - *MIDI faders* (*Settings ▸ MIDI ▸ Faders*, saved in the show): a control
    change on a channel moves a cue's level, opacity, position or scale over a
    range you set (either way round). Press **Add a fader** (or a fader's
    **Learn**), move the fader on the controller, and type the cue's number. The
    same rules as OSC's values apply. A fader with no cue number moves nothing.
    Learn listens only while the MIDI settings are open, on this show and not in
    Show mode. (Tried with the parser and a simulated engine, not a real MIDI
    controller.)
  - *Overrides over OSC* (the masters, *Window ▸ Overrides*): `/newq/master/sound <dB>`,
    `/newq/master/picture <0 to 1>`, `/newq/master/output/<n> <dB>` and
    `/newq/master/display/<n> <0 to 1>` set a master's level, where `<n>` is the audio
    output's or display's place in the show's list from 1, or else its name (any case, `_` for
    a space; a place wins: a display called "2" is reached by its name only if it isn't
    second). Add `/mute` (sound) or `/black` (picture) with 1 or 0 to switch it on or off, or
    with no argument to turn it over, and `/reset` to put it back to normal:
    `/newq/master/display/2/black 1`, `/newq/master/output/Front_fills/mute`,
    `/newq/master/sound/reset`. A level past the fader's ends is kept at them. Like every
    move of a master it is never an edit of the show, and works in Show mode; while Test Mode
    runs, OSC and MIDI faders move no master (the panel is greyed then too). A MIDI fader
    moves a master too: in *Settings ▸ MIDI ▸ Faders* choose the master in place of *Cue*
    (its range is then dB for sound, 0 to 1 for a picture's brightness, and its cue number is
    cleared). An older NewQ opening the show reads such a fader as one with no cue, which
    moves nothing.
  - *Timelines over OSC*: `/timeline/<timeline>/…`, where the timeline is a
    timeline list's name (case doesn't count, and `_` stands for a space), a
    timeline group's cue number, or a reference that can't be mistaken:
    `list:<id>` or `cue_id:<id>` (the group's own id). Where two timelines answer
    to one name, a list wins over a group, the first tab over a later one, and a
    group in the list being worked over one in the main list over any other; the
    status bar says so each time, with the reference to send instead. Commands:

    | Address | Does |
    |---|---|
    | `…/run` (or `start`) | runs it from its playhead (a group from its start), or goes on from a pause; with a place, runs from there |
    | `…/go` | what GO would do to it: run, continue at a pause, leave a loop; nothing while it runs, and nothing to a list at its end |
    | `…/pause` | stops its clock and holds what plays, as the transport's Pause (live inputs stay live) |
    | `…/resume` (or `continue`) | goes on from a pause |
    | `…/stop` | fades it out over 3 s, as a Stop timeline cue does (a number argument is the fade in seconds; a second stop cuts) |
    | `…/hardStop` (or `panic`) | stops it at once |
    | `…/jump` (or `seek`, `marker`) | moves its playhead to a place: running, it plays on from there, else it parks there with its picture |
    | `…/leaveLoop` (or `devamp`) | leaves the loop it is playing, as GO would |

    A place is the first argument (a number of seconds, or a string: `75`,
    `1:15.5`, or a marker's name) or one more part of the address, for senders
    that can't send an argument: `/timeline/Act_1/jump/Interval`. A timeline or
    marker that isn't there is said in the log and nothing is done.
  - *MIDI input*: pick a port and, if you like, a channel. A note-on fires the
    cue whose number is the note number; a program change selects the cue
    with that number; and MIDI Show Control GO (with or without a cue
    number), STOP, RESUME, LOAD (gets the cue ready and puts the playhead on
    it), ALL OFF and RESET drive the transport. On the *MIDI* page *Show control
    device* limits that to messages sent to one device id (and to everyone, 127),
    for when several machines share a MIDI line. Timelines: MSC GO goes on with a
    timeline waiting at its pause as the GO button does, MSC RESUME with a timeline
    group's number continues it, and a note (or an MSC GO with its number) on a
    Run, Pause, Stop or Jump timeline control cue does what that cue does.
- **Audio outputs and channel routing:** on the *Audio outputs* page of the settings,
  add named outputs and put each on any audio device (or the system
  default). Each cue then picks an audio output and the first device channel its
  stereo pair plays on, so one show can feed a PA, a monitor desk and a
  multichannel interface at once. The first audio output is the default for cues
  that don't choose; with no outputs, everything plays on the system default
  as before. NewQ opens each device with the most channels it offers; a
  device that is missing is reported in the panel, and retried while nothing
  is playing.
- **Buses.** *Settings ▸ Audio outputs ▸ Buses* ▸ *+ Add bus*: a named bus with
  its own number of channels (1 to 64), level, mute and matrix to its audio
  output's channels (or one to one if the matrix is empty). A cue's *Bus* (in the
  inspector, or drag its dot onto the bus in the Patch view) sends its sound to
  the bus in place of straight to the output: its *Channels* and *Matrix* are
  then the bus's. A **fade cue** can fade a bus (*Fades: A bus*, a level, a time,
  a curve); the bus keeps the level it was faded to, after the fade cue and
  through *Stop all*, until another fade moves it, *Put back* on its row, or the
  show is opened again. A bus's fade keeps to its fade cue's time: it waits while
  the show is paused or its timeline's clock stands, a fade cue stopped part way
  (*Stop all*, *Panic*) leaves the bus where it had got to, and a timeline jumped
  past a bus fade has the bus faded. A cue whose bus is taken away while it plays
  goes silent. A show with no buses plays exactly as before. LTC from a timecode
  cue never goes through a bus. In a show network a bus plays on the computers
  its audio output is given to, and a computer that joins after a bus fade has
  the bus faded too; a bus can be ducked only by a bus that plays on the same
  computer.
- **Speaker processing.** Each audio output and each bus has *Processing*: up to
  eight bands of **EQ** (high-pass, low shelf, peak, high shelf, low-pass), a
  **delay** to line the speakers up (up to 500 ms, to the sample; not the same
  as the *Sync* page's sound delay, which lines sound up with pictures by
  starting it later), a
  **limiter** (the sound never goes over its threshold; it looks 1.5 ms ahead, so
  the sound is that much later while it is on; a bus's limiter is on the bus's
  own channels, before its matrix, so an audio output fed by several buses needs
  its own limiter) and **ducking**: turned down by an amount while another bus is
  over a threshold (music under a voice-over), going down over its attack, held
  for 50 ms after the other bus was last loud, and back up over its release.
  A bus's sound goes through its audio output's processing too. All of it is off
  until set, and off it changes nothing. LTC goes past an output's processing
  untouched. Tried only in simulation: no real speakers or interface.
- **Sound placed in the room (object audio).** Each audio output's channels can
  be **speakers in the room**: *Settings ▸ Audio outputs* ▸ an output's
  *Speakers in the room* ▸ *+ Add speaker*, then its channel, a name, and where
  it is in metres (x across, y up, z deep: the 3D stage's own, so with a venue
  they stand in the 3D view as small boxes), in the table or by dragging it on
  the plan (seen from above, the stage at the top). A bus ticked **Placed in the
  room** (on its row under *Buses*) pans each cue sent to it over its audio
  output's speakers by where the cue's sound is: the cue's **Place** (x, y, z
  and a spread, in the inspector, or by dragging its dot on the little plan
  there). Two ways to pan: **By distance (DBAP)**, the default, for any layout
  (speakers hung where the rig allows): the speakers nearest the sound are
  loudest, each falling by the *Rolloff* (6 dB each time it is twice as far, as
  in the open air); and **By direction (VBAP)**, from the middle of the
  speakers, between the two (a ring or a wall) or three (a dome) around the
  sound, best with the audience in the middle. Either way the sound is as loud
  wherever it is (the speakers' gains keep its power), a sound right at a
  speaker plays on that speaker, and the spread blurs it over more speakers. A
  file with two or more channels is summed to one point first, at equal power
  (its channels added and divided by the square root of how many: a mono file
  read as a pair comes out 3 dB above its level; a stereo file's left and right
  in opposite phase cancel, as they would in any mono sum), so a cue on such a
  bus has no channels or matrix of its own. A **fade cue** can move
  a sound (*Move its sound in the room*, and drag *To* on its plan): it keeps
  to the fade cue's time as a bus fade does (it waits while the show is paused
  or its timeline's clock stands, *Stop all* leaves it where it had got to, a
  timeline jumped past or into a move has the sound where the move puts it),
  and the sound stays where it was moved for as long as it plays. The plan on
  the *Audio outputs* page shows the sounds playing where they are now. A bus
  placed in the room whose output has no speakers plays as an ordinary bus.
  Moves glide over 15 ms whatever the sound card's buffer, so they never click;
  a sound is placed before its first sample plays. In a show
  network each computer pans its own sound by the show's speakers, and a
  computer that joins after a move has the sound moved too. Tried only in
  simulation: no real speakers have been used with it.
- **Arm and disarm cues:** untick *Armed* in a cue's inspector (or press A, or
  use the right-click menu) to skip it without deleting it, which is handy in
  rehearsal. A disarmed cue is passed over as if it weren't in the list: GO
  fires the next armed cue, auto-continue and auto-follow skip it, a group
  doesn't start it, and firing it by hand (or over OSC) does nothing. A
  disarmed group takes its children with it. Disarmed rows are greyed out,
  and the *Standing by* display shows the cue GO will really fire.
- **Layers and fit modes:** fit (letterbox), fill (crop) and stretch; per-cue
  opacity and volume can be adjusted live. Each picture cue (video, image, text,
  camera) has a **Layer** number in the inspector, from -1000 to 1000: layer 1 is
  drawn on top of layer 0, 2 on top of 0 and 1, and a negative layer goes under
  0. The cue list shows a layer other than 0 after the display's name. A cue
  that comes in with a cut or a crossfade replaces only what is on its own layer
  of that display; cues on the other layers keep playing (a dip to black or white
  still covers, and clears, the whole display). On the same layer the newest is on
  top. A show made before this (opened from an older NewQ) keeps its old way:
  a cut or crossfade there replaces everything on the display, as it did, until
  *Settings ▸ Show ▸ Layers* is turned on. New shows have it on.
- **Changes apply while a cue plays:** edit a cue in the inspector while it is
  on screen and it follows, with nothing to stop and fire again: layer, position,
  scale, rotation and crop, colour correction, effects, opacity, volume, fit, the
  display it is on, how long a picture, text, shape or camera is held, and a
  shape's or text's own settings (shape, size, colour, points, the words, the
  size of the letters), which are drawn again. Things that are fixed when a cue
  starts, such as the file, the in and out points, looping, speed, the audio
  routing and a transition's fade-in time, take effect the next time it is fired.
- **Copy and paste:** Ctrl+C, Ctrl+X and Ctrl+V (or *Edit*, or right-click) copy,
  cut and paste the selected cues, a group with its children. A paste goes after
  the selected cue, or at the end of a selected group, and the pasted cues are
  selected. They get new ids and numbers; a hotkey or MIDI note is left off, as
  with Duplicate. A fade, stop or control cue copied with the cue it aims at aims
  at the copy; copied without it, it keeps its aim in the same show and loses it
  in another. Cut and paste puts the cues back with their old ids (once), so what
  aimed at them still does. The copies stay for the whole session, so open another show
  and paste there (a display the other show doesn't have becomes its first one).
- **Instant GO:** the next cue(s) are decoded ahead of time (a green dot in the
  cue list means a cue is preloaded).
- **Audio/video sync:** video with sound is slaved to the audio clock.
- **Clock triggers:** give a cue (or a group) a *Clock* time in its inspector
  and it fires when the time of day reaches it, to the second, using this
  computer's local time: house-open music at 18:30, a pre-show loop, a reminder
  Wait. The status bar shows the next one and how long is left. A clock cue
  fires only for time that passes while NewQ is running: opening a show at 18:31
  doesn't start the 18:30 cue, a laptop that slept through it doesn't start it on
  waking, and setting the computer's clock doesn't fire the cues it skips. It
  fires again each day the show is left running. Disarmed cues are skipped, and
  the playhead doesn't move.
- **MIDI Time Code triggers:** give a cue (or a group) a timecode in its
  inspector, turn on *Follow MIDI Time Code* on the *MIDI* page of the settings (it listens
  to the MIDI input you chose), and the cue fires when the incoming time
  reaches it, wherever the playhead is. NewQ follows the clock from 24, 25,
  29.97 and 30 fps sources. Cues are fired only by time that actually plays
  past them: locating to a later time doesn't fire the cues it skipped,
  rewinding and playing again fires them again, and stopping and starting the
  clock in place doesn't fire anything twice. Playing from a position fires a
  cue set for that very frame. Disarmed cues are skipped. The current time
  shows in the status bar while it runs. A group's children measure their
  pre-waits from when the group fires. 29.97 drop-frame times are compared by
  their numbers on the clock, which is how MIDI Time Code counts them. MIDI Time
  Code says a source is at 29.97 but not whether it numbers its frames drop frame:
  NewQ counts it non-drop (as its own timecode cue sends it unless set to drop
  frame) unless *MTC at 29.97 is drop frame* is ticked on the same page, for a
  sender that drops.
- **LTC triggers:** timecode can also come in as LTC, the time as sound, on a
  channel of an audio input: turn on *Follow LTC* in *Settings ▸ MIDI ▸ Timecode*
  and choose the input and channel under *Settings ▸ This computer ▸ LTC input* (kept on this
  computer, not in the show). It reads 24, 25, 29.97 drop and non-drop and 30
  fps, either polarity, and a tape running up to 10% fast or slow. With both MTC
  and LTC followed, whichever is running is used, and the other is ignored until
  it has been quiet for half a second. LTC fires the same cues and shows in the
  status bar as MTC does. Nothing is read until the rate is known (the first few
  frames; about a third of a second for 29.97 non-drop and 30, which only the
  frames' length tells apart), and a frame that isn't where the clock should be
  (a misread, a bit lost in a dropout) is held back until the next frame confirms
  it: a real jump in the code is followed a frame late, a misread never fires a
  cue or moves a timeline. In a show network only the primary reads timecode; a
  follower says its own is ignored. (Tried with LTC made by NewQ's own encoder,
  not with a real source.)
- **A timeline that follows timecode:** tick *Follows timecode* in a timeline
  group's inspector. Its clock is then the incoming code (MTC or LTC, as the show
  follows), counted from *Code at its start* (01:00:00 means the code 01:00:00:00
  is the timeline's 0, exactly, at every rate, 29.97 non-drop included; before it,
  the timeline waits; a start with frames is typed 01:00:00:12, at the rate coming
  in). The code starting starts
  it; a jump in the code (a locate) jumps it once; a code running a little fast
  or slow is followed by running the timeline up to 15% faster or slower, so
  jitter and drift never make the picture jump. When the code stops, the timeline
  runs on by itself for the *Freewheel* (2 s unless changed), then, as *Then*
  says, pauses with the picture held, or carries on as if started by GO; the code
  coming back takes it again from where the code is. A timeline stopped by hand
  stays stopped until the code stops and starts again or jumps. In a show network
  only the primary reads the code; the other computers follow its timeline as
  they follow any. A sound clip keeps up with a timeline running fast by skipping
  ahead a little at a time, but one running slow lets its sound run ahead.
  (Tried in simulation only: no real LTC source or desk.)
- **Undo and redo:** Ctrl+Z and Ctrl+Y (or the Edit menu) step back and
  forward through edits to the show: cues, their order and groups, outputs,
  audio and remote settings. Dragging a slider or typing a name is one step
  however long it takes, and each button or menu action is a step of its own.
  Up to 200 steps (or 64 MB) are kept. Undo never stops what is playing, and
  opening or creating a show starts a new history. While you are typing in a
  text box, Ctrl+Z undoes the typing there instead.
- **Autosave and recovery:** every 30 seconds, unsaved changes are copied to
  `<show>.newq.recovery` beside the show (a show that has no name yet uses the
  temporary folder). If NewQ doesn't close properly, the next start offers, in
  the window, to restore them. Saving, or choosing not to save when closing, deletes the copy.
  If you decline the offer the copy is kept as `.recovery.old` rather than
  deleted. Saving writes to a temporary file and renames it, so a crash during
  a save can't leave half a show.
- **Waveform and visual trimming:** audio and video cues draw the file's
  sound under *In / Out* in the inspector, with the played part highlighted.
  Drag the yellow ends to set the in and out points by eye (the *In / out*
  mode); a click moves the nearer end. Slice markers and a level envelope are
  set on the same waveform (*Loops and slices*). The in point can't pass the out point, and dragging the out
  end to the end of the file clears the out point. The sound is read once in
  the background and kept, so even long files only wait the first time. A file
  with no sound (or an image) shows no waveform. The In / Out boxes still take
  typed times, and both stay in step.
- **Lining sound up with picture:** *Settings ▸ Sync* sets how long to hold
  back the sound and the picture, in milliseconds, for the whole show, and
  again for each audio output (a Bluetooth speaker, a long cable run) and each
  video output (a projector that processes its picture). Whichever arrives
  first is the one to delay: if the picture is ahead, delay the picture. A
  video with its own sound keeps the two together whatever the delays are.
  *Add a sync test cue* makes a looping clip that flashes white and beeps
  together once a second, to adjust by eye and ear. Delays are saved with the
  show, change cues as they start, and go up to 2,000 ms. A picture held back
  also appears late, so a fade-in starts that much later.
- **Cue sheet export:** *File ▸ Export cue sheet…* writes the cue list as a
  web page to print (landscape, with the header repeated on each page, groups
  shaded, children indented and disarmed cues struck through) or, if you name
  the file `.csv`, as a spreadsheet file (UTF-8 with a byte order mark, so
  Excel reads accents and symbols correctly). Each cue has its number, name,
  type, target, fades, pre-wait, duration, continue mode, whether it is
  armed, hotkey, MIDI note, timecode and notes. A timeline's clips also have
  their *Start* on its clock, their *Track* ("V2 · Layer 1", "A1 · Main",
  "Cues") and the other displays a picture is *Also on* (their pre-wait column is
  left empty, since on a timeline it is the start); pauses and loops say what they
  do in the *Target* column, and the timeline's markers follow its last clip as
  rows of their own ("Marker", the name, its time).
- **Media manager:** *Tools ▸ Media manager…* lists every file the show uses and
  which can't be found, and it opens by itself when a show is opened with
  files missing. *Search a folder for missing files…* looks in a folder (and
  everything inside it) for files with the same names, preferring the one in
  matching folders when a name appears twice, and relinks them all in one go.
  *Find on this computer* searches this machine's folders and disks for the
  missing files' names in the background (the show's own folder and the usual
  media folders first, then your home folder and any other mounted disks,
  skipping hidden, system and application-data folders, for up to 90 seconds)
  and suggests a file for each one as soon as it turns up, best match first,
  with *Use suggestion* on the row and *Use all suggestions* at the top.
  *Locate…* on a row links one file by hand, and every cue using that file
  follows. *Copy all media into a folder…* gathers every file into one folder
  (name clashes get a number, existing files are never overwritten, the
  originals stay put) and points the cues at the copies, so a show and its
  media can move together. Copying runs in the background with a progress bar.
  Each relink or copy is one step in the undo history; the copied files stay on
  disk if you undo it. The 3D stage's venue model and the model files its screens
  are made of are among the show's files, each once, with the files each reads
  beside it (its materials and pictures, which can only be put back beside it and
  are copied into folders of their own beside the model's copy). A screen made of
  an object of the venue follows the venue when the venue is found again.
- **Show files** are plain JSON (`.newq`) with media paths stored relative to
  the show file, so a show folder can move between machines. Each file says
  which NewQ saved it. A show saved by a newer NewQ still opens: a strip over
  the window says so, cues of kinds this NewQ doesn't know are kept and marked
  *made in a newer NewQ: can't play here* (GO on one only moves on), settings it
  doesn't know are kept or fall back (a transition fades in, a fit letterboxes,
  an effect does nothing), and the first *Save* asks for a new name so the
  newer file isn't replaced by a copy that may lack some of it.
- Drag and drop media files onto the window to create cues.
- **Graphics device recovery:** if the graphics driver resets or the card is
  taken away mid-show, NewQ notices, says so in the status bar, and starts the
  main window and every output window again on a new device, usually in well
  under a second. Cues keep playing; a picture may blink out for that moment.
  NewQ always draws with a graphics card when there is one. If the only thing
  offered after a reset is the system's software renderer (on Windows
  *Microsoft Basic Render Driver*, which draws a picture every few seconds),
  NewQ uses it only to keep going, says so in red in the status bar (and, on a
  display computer, on the primary's row for it and in the network test's
  report), keeps looking for the card every few seconds, and moves back onto it
  as soon as it is offered again. A NewQ that started in software (with no card
  lost since) looks for a card for its first quarter of an hour, then stops
  (restart NewQ to look again). A display change in the middle of a frame no
  longer stops an output window's drawing.
- **A screen without its graphics driver (Windows):** when the driver for the
  graphics chip a screen is wired to is missing or has failed (Device Manager
  shows the chip with a warning, often *Code 31* or *Code 43*), Windows runs
  that screen through its *Microsoft Basic Display Adapter*, and every picture
  on it is drawn a few times a second. NewQ says so for that screen, plainly:
  *Screen 1 (B173HAN04.9) is run by Windows' basic display driver: install the
  graphics driver for this computer*: in the status bar (and in *Displays*
  beside the monitor), on the primary's row for a display computer, and as a
  problem in Test Mode's report. Install the graphics driver from the
  computer's or the chip's maker (on a laptop, often both the built-in and the
  separate graphics card need theirs), then restart the computer. Macs and
  Linux say nothing new.

## The 3D stage

See the show in the room before you are in it: a model of the venue, the
screens placed in it, and each screen showing what its display is showing now,
test patterns and cues alike. It is for planning: projectors can be stood in
the room to plan a rig and their light drawn (below); a projector ticked
*Mapped* lets the 3D model drive its display (tried only in simulation).

- **Where it is.** *Settings ▸ 3D stage* has a 3D view that stays at the top
  while you work, and under it a tab for each part of the stage: *Venue*,
  *Screens*, *Projectors*, *Viewpoints* and *Displays* (the displays that show
  the stage). Only the tab scrolls, so the view keeps showing each change as you
  make it; drag the line under the view to make it taller or shorter. The page
  uses the whole width of the window. Where the settings have little height
  (the classic window, under the transport) the view stands to the left of the
  tabs instead, and its handle makes it wider; in a very small pane all of it
  scrolls. Picking a screen or a projector in a view opens its tab. A Preview
  pane in its *3D stage* mode shows the stage too (several panes can, each from its
  own angle).
- **Start.** *Load a venue model…*, *Use a sample venue* (an arena, a
  proscenium theatre, a thrust stage, a black box, a club, a festival main stage
  or a ballroom, with its usual screens and viewpoints if you like), or *Add a
  screen*. A venue is optional: screens can be placed on their own, on a floor
  grid in metres. *Export as .glb…* saves a sample as a model to change in
  Blender or another 3D program; load it back with *Load a model…*.
- **Venue models.** glTF (`.glb`, or `.gltf` with its files beside it) and OBJ
  (`.obj`, with its `.mtl` and pictures). glTF is in metres with Y up; for an
  OBJ choose what its numbers are in (metres, centimetres, millimetres, inches,
  feet) and whether Z is up (3ds Max, SketchUp and CAD programs). **FBX can't be
  read yet:** export the model as glTF (`.glb`) from your 3D program (Blender,
  Maya, 3ds Max, Cinema 4D and SketchUp all can), or as OBJ. *Brightness* dims
  a bright model so the screens stand out; the model is read on a thread of its
  own, and a very large one is said in the status bar (one too big for the
  graphics card in one piece is drawn in pieces). A model reads only files in
  its own folder (and folders within it): a name with `..`, a drive or a full
  path is refused, as is anything that isn't a plain file.
  *Shown* off hides the model from the 3D views only: it still stands in the
  projectors' light, so a mapped projector still sends no picture where the
  room is in front of a screen.
  A screen made by a newer NewQ, of a shape this one doesn't know, is kept as
  it is (and saved so) but not drawn.
- **Screens.** *+ Add a screen*: a flat 16:9 screen, a curved wall (part of a
  cylinder, its width measured along the curve), a jumbotron (four screens
  round a hung box, and one underneath) or an angled LED wall (panels in
  columns, each turned a little). Each has a name, a position and a turn (yaw,
  pitch, roll), its size, and what it **shows**: a display's picture, or only
  part of it (*Only part of the picture*: left, top, width, height), for a
  screen that shows its share of a wider picture. A projector of a blended pair
  shows the whole picture the pair makes, as the audience sees it.
  *Duplicate* and *Delete* are beside the name. A new screen shows the first
  display.
- **Screens made of a model.** *+ Add a screen ▸ From the venue model…* makes
  one of the venue model's objects a screen: pick it from the list of the
  objects' names, or choose *Pick it in the 3D view* and click it. It stays
  where it is in the room, and is no longer drawn as part of the venue;
  deleting the screen gives it back to the venue. (A sample venue's objects
  can't be: export it as .glb and load that.) *From a model file…* makes a
  screen of a whole glTF or OBJ file, read as the venue is, placed where the
  file puts it. Either way it is a screen like any other: it shows a display,
  is moved by cues, mapped onto, lined up on (points snap to its corners) and
  lit. Its picture goes on through the model's own picture layout (its UVs).
  Its row says, in words, when the model has no picture layout ("lay its
  canvas out from a seat"), when its layout overlaps itself, and when it has
  more triangles than are drawn (200,000 a screen). The model is read in the
  background and read again when its file changes on disk; on the show
  network its file goes to the other computers with the venue's, and the row
  says when it is still arriving or why it couldn't be read. Its size is
  written into the show when it is made, so every computer works out the same
  kind and the same mapped projectors for it even before its file has come.
  Tried only in simulation.
- **Looking round.** Drag to turn round the stage; right-drag, middle-drag or
  Shift-drag to slide; the wheel to come closer; double-click (or **F**) to see
  all of it. Click a screen or a projector to pick it: its settings open on
  its tab.
  *Viewpoint ▸ Save this view…* keeps where you are looking from, with a name;
  *Viewpoint* goes back to it. *Grid* shows a floor grid in metres; *X-ray*
  makes the venue's walls see-through, so the screens show through them.
- **A display can show the stage.** On *Settings ▸ Displays*, a display's
  *Shows* can be *The 3D stage, from* a saved viewpoint (or *all of it*)
  instead of its cues: on its monitor, in any stream or recording it sends, and on the
  projectors that share its picture. It is drawn at the display's size every
  time something changes (a picture on one of the screens too, a test pattern
  or a still, though nothing plays), before any preview, never held back as a
  preview is. A display that shows the stage can't also be a picture on one of
  the stage's screens (it would show itself): that screen is left blank. A
  projector that shows part of another display's picture shows that display's
  stage, and a sub display can't show the stage. Renaming a viewpoint keeps the
  displays that show the stage from it. The 3D stage page's *Displays* tab
  lists them, each with *Open on the Displays page*, which goes to that display
  there.
- **The previews still give way.** The 3D views are previews: while a display
  misses pictures they are drawn less often, smaller, then held, as every
  preview is, and never above the *Resolution* set for the previews. A display that shows the stage is not (unless only the previews
  show it: no window and no stream). With no 3D view open and no display
  showing the stage for half a minute, what the stage held on the graphics
  card is let go.
- **In a show network** the stage is part of the show, so every computer has
  it, and the venue's model goes to the other computers with the media, with
  the files it reads beside it (a glTF's data and pictures, an OBJ's `.mtl` and
  pictures). Until they have come, a computer draws the screens without the
  room and says the venue is still arriving; the room appears once it is here.

### Projectors in the room

Will the picture fill the cyc from the balcony rail, and how bright will it be?
Stand a projector in the 3D stage and see, before hiring anything.

**For one projector on one flat screen you don't need any of this:** the four
corners on the *Displays* page line its picture up with less work. Projectors
here are for planning a rig: where to hang one, which lens, how big, sharp and
bright the picture is, on any screen, curved wall or set.

- **Add one.** *Settings ▸ 3D stage ▸ Projectors ▸ + Add a projector*:
  *Aimed at* a screen stands it square in front of that screen, where its
  picture fills it (a standard zoom, 10,000 lumens, the first display not
  already a projector); *From My projectors* adds one you kept; *Blank* puts one
  10 m out, pointing at the stage.
- **Its lens.** Pick *Ultra short throw (0.25)*, *Short throw (0.5)*,
  *Standard zoom (1.2 to 2.0)*, *Long zoom (2.0 to 4.0)* or *Very long zoom (4.0
  to 7.0)*, or type the **throw ratio**: how far away it stands for each metre
  of picture width (a throw of 2 means 10 m away for a 5 m picture). *Zooms*
  gives the range a zoom lens goes between, and a slider for where it is set.
  **Lens shift** moves the picture up or right without tilting the projector,
  as a share of the picture: 50% up puts the picture's bottom edge level with
  the lens. Data sheets give shift in different ways, so check yours.
- **Its brightness** in lumens, as its data sheet says (they tend to be
  generous), and its **pixels**: its display's where NewQ knows them, else
  chosen (1280 × 800 up to 4096 × 2160).
- **Where it stands** (*Position*, in the stage's units) and **which way it
  points** (*Turn*: yaw, pitch, roll). *Point at* turns it, where it stands,
  so its picture's middle (lens shift and all) lands on a screen's middle.
- **What it gives**, under its settings, about the screen its picture's middle
  lands on: "Picture on Screen 1: 5.8 m by 3.3 m, fills 96% of it", what
  spills over which edge, "about 520 lux there, about 165 nits to the audience
  (if nothing is in the way)", how far the lens is, and "One pixel is about 3
  mm there". A lens set past its zoom's end says so.
- **Fit to a screen**: *Move it to fill* a screen (square on, at the distance
  where its picture fills it without spilling, with its lens shift), or, for a
  zoom lens, *Zoom to fill it from here*. **Which lens from here?** says the
  throw ratio that fills the screen it points at from where it stands, and the
  usual lens that does it; *Use that lens* sets it.
- **In the 3D views** each projector is a small grey box (click it to pick
  it), with its light drawn as lines: its cone from the lens, and its picture's
  outline where it lands on the screens and the venue (the picked one's in
  yellow, the others' in blue). The lines show through walls. *Viewpoint ▸
  Through Projector 1* (or *Look through* on its row) shows the room as its
  lens sees it, lens shift and all, with the rest shaded; drag, the wheel or
  **Esc** leaves it. With the pointer over a screen or the venue the view says
  what lights it there: "Projector 1 + Projector 2 · about 410 lux · about 130
  nits · 1 pixel ≈ 3 mm" (the light of each projector that reaches it with
  nothing in the way, added up).
- **My projectors.** *Keep in My projectors* keeps a projector's lens,
  brightness and pixels on this computer (not in the show), to add again in
  any show. No list of makes and models is built in: wrong numbers would be
  worse than none.
- **How the light is worked out**, simply: the lumens spread evenly over the
  picture, falling off with the square of the distance and with the angle the
  light meets the surface at; nits are lux times the screen's gain over π (a
  matt white screen). 10,000 lumens on a 16:9 picture 6 m wide is about 494
  lux, 157 nits. Left out: lenses being dimmer at the edges, a screen's gain
  falling off to the side, black not being black, and light bouncing round the
  room. Treat the numbers as a guide.
- **Light.** Tick *Light* over a 3D view (the Preview pane's *3D stage* mode or
  the view on *Settings ▸ 3D stage*) and each projector throws its display's
  picture into the room: onto the screens and the venue, fading with distance
  and angle, with shadows where something is in the way, and adding up where
  projectors overlap. What it throws is what its display sends, its corners,
  mesh, part of a wide picture and edge blend included, so you can see your
  blend at work: set the blend widths and the bright band in the overlap
  fades. A projector with no display throws plain white. A screen no
  projector reaches (an LED wall) keeps its own picture. *Show* chooses what
  you see:
  - *Picture*: the light as it lands. *Auto exposure* shows the brightest
    projector's light on its screen as full white; untick it to set the nits
    shown as white yourself.
  - *Brightness*: how bright each place is at full white, in colours (under
    50, 50 to 100, 100 to 200, 200 to 400, 400 nits or more). Edge blends
    aren't counted here (an overlap shows as the sum of both): *Picture* shows
    them.
  - *Overlap*: how many projectors light each place (one, two, three or more).
  - *Pixel size*: how big a pixel is where it lands (under 1 mm up to 10 mm or
    more; the finest projector's where they overlap).

  The colours have a key in the view's corner. The light is the view's own,
  like the grid: each view has its own, nothing is saved in the show. A view
  lights at most 16 projectors (it says so if there are more). It is preview
  work: it gives way to the displays like every preview, drawing smaller
  pictures and shadows when they need the computer. A display that shows the
  stage shows it without light. A graphics card that can't draw the light
  shows the view without it, and says so.
- **Where a moving screen is.** A screen a *Move a screen* cue names is drawn where it is now in
  the 3D views, in their light and through mapped projectors (left out of their baked picture and
  drawn live, hidden behind what stands in front of it). Its row on the Screens tab says where it
  is *Now at*, and *Put at ▸* puts it at home or where one of its cues leaves it, at once, without
  changing the show: for rehearsals, and after a restart mid-show. The Active panel has the same
  rows under *Screens that move*, and they work in Show mode too. Making a screen movable redraws
  the mapped projectors' pictures once; a GO never does. NewQ moves the picture as the cue says;
  it doesn't know where the scenery is. Tried only in simulation.
- **A screen's kind.** Each screen has a *Kind* on the Screens tab:
  *Projection, front*, *Projection, rear*, *LED or monitor* (it makes its own
  light: the light leaves its picture as it is and no mapped projector maps
  onto it), or *Works it out* (the default): a screen a projector's beam
  reaches, where everything stands, is projection, any other is LED. The row
  says what it came to ("Works it out: projection, front"). It is worked out
  from where things stand, not as they move, so a screen never changes kind
  while it travels through a beam.
- **Mapped** (tried only in simulation). Tick *Mapped* on a projector and its
  display shows the stage's screens as that projector sees them, instead of a
  picture of its own: each of its pixels shows the content of the spot on a
  screen it lands on. The content is on **canvases** (below). The projector's
  display then takes no cues; on the Displays page its *Shows* reads "The
  stage's screens, through Projector 1", its corners, warp and part of a
  picture are greyed (and kept, for when *Mapped* is switched off), and cues
  still sent to it are counted and not seen. A projector shows at most four
  canvases; past that its row says which are left black. The tick is greyed
  while the projector has no display, or while a screen shows its display
  (it would show itself): *Give Screen 1 a new canvas, and map it* does both
  in one click. For one flat screen, the four corners on the Displays page
  still do the same job with less work.
- **Line up** (tried only in simulation). *Line up…* on a projector's row
  finds where it really is from points: the page becomes two panes. On the
  left, the model through the projector's lens: click a spot you can find in
  the room (a click snaps to the nearest corner of a screen or facet; hold
  Alt to place it freely). A numbered cross appears on the projector and in
  the right pane, the projector's picture: drag the number, or click it and
  use the arrow keys (one pixel, Shift ten, Alt a tenth) while you watch the
  wall, until the cross sits on that spot. Do it for four spots or more.
  After every nudge NewQ works out where the projector is and says so in
  words under the panes ("Lined up to within about 2 pixels", which lens
  numbers it worked out and why not the others, a point that disagrees with
  the rest by name); the model's outline as that answer throws it is drawn
  in the picture pane and on the projector. Four points find where it stands
  and its aim with the lens as entered; six or more, not all on one flat
  surface, the throw too; eight or more, the lens shift. *Done* moves the
  projector there and keeps the points (one step to undo); *Cancel* leaves
  it as it was; *Back to before line-up* (in the panes, and on the row any
  time after) puts it back where it stood before it was first lined up. A
  projector with a display asks first, since its display shows black and the
  crosses meanwhile (or, ticked, its picture dimmed under them). Points on
  one flat screen that only fit a picture flipped left to right are refused.
  A line-up in progress is kept in `lineup-draft.json` in the node folder, so
  after a restart the page offers to carry on. It isn't possible in Show
  mode (one in progress is put away and offered again after), on a computer
  that follows a primary, or while Test Mode runs. From the primary the
  crosses go to the computer that drives the projector. Moving a screen the
  points are on in the model afterwards (its place or its shape) makes the row
  say the line-up is out of date: *Line up…* again to check it. A cue moving
  the screen doesn't.
- Screens can move on a cue (*Screens that move*, below); line up with them at
  home. The points go on screens only (not on the
  venue model's own corners). The read-outs, the
  light and mapping are sums: nothing here has met a real projector, a light
  meter or a real graphics card (only a software one).
- A show with projectors opened in 0.25 plays as before; saving it there
  drops the projectors.

### Canvases

A **canvas** is a display with no monitor that a screen of the 3D stage shows.
You send cues to it as to any display; the screens show it, and the mapped
projectors that light those screens show each part of it where it lands. A
canvas is worked out, never set: a display becomes one when a screen shows it
and stops being one when it gets a monitor or no screen shows it. A display
with a monitor that a screen also shows (an LED wall's) stays a display and
says "Also on the stage: LED wall".

- **Make one.** *Settings ▸ Displays ▸ + Add ▸ Canvas* adds a display with no
  monitor and a picture size of its own (1920 × 1080 to start with); its row
  offers *Put it on a screen*. Or, on a screen's row (*Settings ▸ 3D stage ▸
  Screens*), *Shows ▸ New canvas…* makes one and points the screen at it.
- **Where it shows.** Its row on the Displays page has the tag *Canvas*,
  "Shown on: Cyc, Portal left" (each a button to that screen) and "No monitor
  (a canvas for the stage's screens)". Every menu of displays names it "Cyc
  content (canvas)" (a cue's *Display*, the Preview pane, the multiview, a
  projector's *Is display*), and a mapped projector's display "Projector 1
  (shows the stage's screens)", greyed in a cue's *Display* menu. In the new
  interface's Patch view a canvas's node says "canvas → Cyc", and a mapped
  projector's display takes no cue dropped on it. The 3D stage's *Displays*
  tab lists the canvases and what they feed.
- A canvas's delay (*Settings ▸ Sync*) is the one that counts for what is on
  it, for every projector that shows it.

### Laying a canvas out from a seat

*Tried only in simulation.* Normally each screen shows its own part of its
canvas (the screen's *Only part of the picture*). A picture spread over
screens at different depths and angles then breaks where they meet, seen from
anywhere. A canvas's row on *Settings ▸ Displays* has **Laid out**:

- **Each screen its part** (the usual): as before.
- **Seen from a seat**: the canvas is thrown from one point (*Seat*, *Looking
  at*, and the *Field of view* top to bottom; its shape is the canvas's own)
  onto every screen that shows it. From that seat it is one unbroken picture
  across them all, as if the screens were one window. *From viewpoint ▸* copies
  a saved viewpoint's place, aim and field of view in (a copy: deleting the
  viewpoint changes nothing). Look through that viewpoint in a 3D view to see
  it as the seat does.
- **Straight across**: the same, thrown in parallel from a direction, a width
  in metres wide: a wash across a floor or a cyc that doesn't grow with
  distance.

It looks right **from that one seat only**: from anywhere else the picture
breaks where screens at different depths meet, and the row says so. A screen
outside the throw, or behind the seat, is black. While a canvas is laid out,
each screen's own part of the picture is set aside (its row says so, and the
part is kept for when you switch back). Moving screens follow: the picture is
thrown onto them where they are now. The mapped projectors, the 3D views and
the light all use the same throw. Only a canvas is laid out: an LED wall's
display (one with a monitor) sends its picture as it is. NewQ 0.28 and older
draw a laid-out canvas as each screen its part, and drop the layout when they
save the show.

### Screens that move

*Tried only in simulation: no real scenery, winch or projector yet.* A
**Move a screen** cue (*Cue ▸ Add ▸ Move a screen*) takes a screen of the 3D
stage from where it is to a place over a time: a wall that tracks downstage,
a flat that flies in, a revolve that turns. The projectors, the 3D views and
the light go with it.

**NewQ moves the picture as the cue says. It doesn't know where the scenery
really is.** If the scenery is half a second late, the picture is half a
second ahead of it. A screen with a few resting places (most theatre) is
exactly right; a picture that has to stay stuck to scenery while the audience
watches it travel needs tracking, which NewQ doesn't do yet.

- **The cue's page.** *Screen* (which one), *Takes* (seconds; 0 jumps) and the
  *Curve*. Under *To*, each of *Across (X)*, *Up (Y)*, *Towards the audience
  (Z)*, *Turn*, *Tilt* and *Roll* is ticked to move it there or left where it
  is, in metres and degrees as on the Screens tab. A turn keeps counting: 720°
  is twice round. *Use where it is now* takes every number from where the
  screen is, so you move it (or put it) where you want and press that; *Put
  the screen there now* jumps it to where this cue leaves it, for rehearsals.
  The page says where the screen is now.
- **Where it stays.** A screen stays where its last cue left it after the cue
  is over. *Stop all* and *Panic* don't send it back or stop it on its way:
  stopping the sound doesn't stop a winch. A cue moves only the numbers it
  gives, from where the screen is, so one cue can move a wall while another
  turns it. Opening a show puts every screen at home (its place on the
  Screens tab), and so does restarting NewQ: after a restart mid-show, *Put
  at* (on the Screens tab, and *Put the screen there now* on a cue) puts it
  where it was. Where screens are is never saved in the show.
- **On a timeline** a Move a screen clip moves with the timeline's clock and
  waits at its pauses. A seek or jump doesn't move screens (not yet): after
  one, *Put at* puts a screen where it should be.
- **On a show network** every computer moves the screen at the same shared
  time, so two projectors on two computers keep the picture on it together. A
  computer that joins late, or a backup that takes control, learns where the
  screens are from the primary; one that finds it disagrees with the primary
  eases to it over half a second rather than jump. A NewQ before this one keeps
  the cue in the show and doesn't play it.
- A screen a Move a screen cue names is drawn live by its projectors; it is
  left out of their lens maps, so moving it never makes the maps again.

## Show network: several computers

*New, and not yet tried on a real show network: try it between your own
computers before a show, and run the network test (below).* Several computers
run one show together. You run the show from one of them (the *primary*); the
others (*display computers*, and a *backup*) show pictures and play sound in step
with it. Each computer plays from its own copy of the show and of the media, so
no picture travels over the network while the show runs: only small messages (GO,
a seek, an edit) and a shared clock. A display computer keeps playing if the
primary goes away.

**What you need.** NewQ (the same version) on every computer, and a network
between them. A wired network (an Ethernet switch, ideally one just for the show)
is strongly recommended; Wi-Fi works, but its timing is looser and NewQ says so
where it matters. Nothing has to be set up on the network itself.

### The quickest way to make a display computer: NewQ Display

Every download has a second program beside NewQ: **NewQ Display** (*NewQ
Display.app* on a Mac, *NewQ Display.exe* on Windows, `newq-display` on Linux).
Open it on a computer with projectors or screens and that is all you do there:

- It asks nothing. There is no control window and no start-up picture: every
  monitor goes full screen at once with a quiet grey card saying the
  computer's name and which of its screens it is (*Assistant · Screen 1*,
  *Screen 2*…, numbered as the primary's Displays page and Test Mode number that
  computer's monitors, even when there is only one), its address and *Waiting
  for a NewQ primary on this network*. A monitor plugged in later gets a card
  too. The card is for start-up, so you can see every projector and screen is
  on and working: it stays until the primary plays its first cue, and from then
  on, for as long as NewQ runs, a screen is black whenever nothing plays on it.
  The card never comes back between cues (not when a cue ends, not if the
  computer drops out of step for a moment). No window is shown before it has
  drawn its first picture full screen, so nothing white or half-sized flashes up
  while NewQ starts.
- If no primary has reached it after about 20 seconds, the card says so: *Not
  reached by a primary yet*. If the primary lists the computer but can't add it,
  the firewall on the display computer may be blocking NewQ (on Windows its
  "allow access" question can hide behind the full-screen card: Alt+Tab).
- On the computer you run the show from, it appears under *Waiting to join* on
  *Settings ▸ Show network*: *Add to the show* and it is a display computer of
  your show, with nothing more to choose. It finds its primary again by itself
  after either of them restarts (no click on either).
- **Only NewQ Display opens display mode.** Opening NewQ itself on a display
  computer shows its normal window (locked: the show is run from the primary),
  with a line saying it is a display computer of the primary's show and two
  buttons: *Open as a display computer* (display mode now) and *Leave the show
  network*.
- **A show remembers its computers.** If you open your show on a different
  primary (a spare laptop, a new booth computer), the display computers the show
  uses that are waiting are added by themselves: the show vouches for them. A
  computer still in another primary's show network is never taken; it shows as
  *in another show network* until that primary releases it.
- **To quit it:** Ctrl+Q (Command-Q on a Mac), as its card says. Alt+F4 on
  Windows does the same.
- Keep NewQ Display in the same folder as NewQ (on a Mac, put both in
  *Applications*). It finds NewQ there and starts it as `newq --display`; if it
  can't find NewQ it says so.
- **On Windows, stop Windows Update changing the graphics driver during a
  show.** Windows can install or update the graphics driver by itself, in the
  middle of a show: it happened in a test, the screens blinked and NewQ had to
  recover its pictures. Before a show, pause updates (*Settings ▸ Windows
  Update ▸ Pause updates*). On Windows Pro you can also keep drivers out of
  Windows Update for good: in the Group Policy editor (`gpedit.msc`),
  *Computer Configuration ▸ Administrative Templates ▸ Windows Components ▸
  Windows Update ▸ Manage updates offered from Windows Update*, turn on *Do not
  include drivers with Windows Updates*. Do this on the primary too.

### Setting it up, step by step

1. **Install NewQ on every computer** and open it once.
2. **On each display computer** (the ones with projectors or screens): open
   *NewQ Display* (above), or in NewQ *Settings ▸ Show network*, tick *This
   computer is part of a show network*. With NewQ Display that is all you ever
   do there; joined from NewQ's own window, it keeps that window (locked) once
   added, until you press *Open as a display computer* on its banner or open it
   with NewQ Display from then on. NewQ asks the system to let it use the network the first time
   (allow it). To have it come back by itself after a power cut, tick *Starts
   at login* on its row on the primary (or on the computer itself), so a
   computer up in a truss never needs a keyboard again.
3. **On the computer you run the show from:** open your show, then *Settings ▸
   Show network ▸ Run the show network from this computer*.
4. **Add the computers:** they appear under *Waiting to join*; *Add to the show*
   on each. Give each its role from its row's menu: *Display*, or *Backup* for a
   second control computer. *Identify* shows a computer's name, which of its
   screens each one is (*Screen 1*, *Screen 2*…) and its address, big on black,
   on each of its screens for a few seconds, if you aren't sure which is which.
5. **Displays:** in *Displays*, give each display of the show a monitor: the menu
   offers every computer's monitors beside this one's.
6. **Sound:** in *Settings ▸ Audio outputs*, tick *Plays on* for the computer (or
   computers) each audio output should play on, and pick its device there.
7. **Media:** nothing to copy. The show's files go to every computer by
   themselves (below). For content you may use later, add its folder under
   *Settings ▸ Media ▸ Folders to keep on every computer* at load-in.
8. **Wait for "In step"** on every row of the Show network page, then run the
   network test (below) once. Then rehearse as usual: everything you do on the
   primary happens on every computer.

### The computers

- **Off unless you turn it on.** A NewQ that isn't part of a show network opens
  nothing on the network (no firewall question).
- **The computer you run the show from:** *Settings ▸ Show network ▸ Run the
  show network from this computer*. It becomes the *primary*.
- **Every other computer:** tick *This computer is part of a show network* on
  the same page (or start it with `newq --join`, handy for setting up several).
  Added as a display, NewQ opened this way keeps its control window (locked);
  its screens become the display computer's only through NewQ Display, start at
  login, or the banner's *Open as a display computer*. (`newq --primary` does
  the primary's button.)
  `newq --display` (what NewQ Display starts) switches it on and makes it a
  display computer from the first moment, before any primary has added it. It
  never undoes a computer's place in a show network: one already added stays
  with its primary, the backup stays the backup (with its controls), and a
  computer running a show network stays its primary (switch its network off
  first). `--display` and `--primary` together do neither.
- **Adding them.** On the primary they appear under *Waiting to join*; *Add to
  the show* makes one a display computer of this show. It then follows only
  this show network until it is released, and remembers it after a restart.
  The primary tries every address the computer was heard on (wired, Wi-Fi, a
  VPN), best first. If it still can't connect after about 10 seconds, the row
  says so, with each address tried, the kind of network and why it failed
  (*Can't reach WNO-2: tried 192.168.1.22:47820 (wired): connection refused.*);
  for a Windows computer it adds that Windows Firewall may be blocking NewQ
  there (its question can hide behind the full-screen card). It keeps trying.
- **One NewQ per computer.** Opening NewQ while it is already open (another
  copy, another download, NewQ Display) brings the open one to the front, hands
  it the show you opened, if any (it asks about unsaved changes first, as
  *File ▸ Open* does; never while something plays, a test runs or the computer
  follows a primary: the status bar says so), and the second copy closes with a
  short message. Two
  copies would share the computer's place in a show network. If two NewQs with
  one identity are heard anyway (one copied from another computer's settings,
  or an older NewQ left open), every page says so in red, and the other
  computers keep to the one they are connected to.
- **A row per computer** on the primary: online or not, its role (*Display* or
  *Backup*, chosen from the menu and written on that computer at once), its
  name (*Rename*), NewQ version (a different one is said plainly), wired or
  Wi-Fi where it can tell, free disk, its monitors and sound devices.
  *Identify* shows the computer's name, the screen's number and its address big
  on black on each of its screens for a few seconds, then what was there comes
  back;
  *Release* sends it back to waiting. On the other computer the page and the
  status bar say which primary it follows.
- **Addresses.** Each computer's row shows the address it is connected on and
  the kind of network (*Wired · 192.168.1.20*; the port only when it isn't the
  usual 47820); one offline shows its last known address. The page shows this
  computer's own addresses, one per network connection, so you can read them
  out, and a follower's page names its primary with its address.
- **The local network, not a VPN.** A computer with a VPN on (or Wi-Fi as well
  as a cable) is heard on several addresses; NewQ uses the best: the same wired
  network as this computer first, then Wi-Fi, a VPN last, and never a VPN while
  a local way exists. The shared clock and the media use the same address. The
  page says when a VPN is on, here or on another computer (*A VPN is on: it can
  slow the show network. NewQ is using the wired network (192.168.1.10).*), and
  when a computer is connected through one. A VPN that inspects local traffic
  can still slow the local network itself: turn it off for the show if the
  round trips on the page are more than a few milliseconds.
- **Displays and sound on other computers.** On the primary, *Displays* offers
  each computer's monitors beside its own: a display given another computer's
  monitor opens no window on this one (its picture is still in the preview).
  An *Audio output* can be ticked for any of the computers (the primary
  included, several at once: separate rooms, a booth monitor), with a device
  from that computer's list; one given only to other computers opens no
  device here. The show file keeps which computer each is on; a show that
  uses none of this is saved exactly as before.
- **Finding each other.** Computers announce themselves once a second on every
  network connection (UDP port 47820 and the next few; several NewQs on one
  computer each take the next free one). Where a network drops these
  announcements, type the other computer's address under *Add by address*.
- **Passcode (optional).** Only for a network that carries more than one show:
  set one on the primary and the computers of the show obey no primary that
  doesn't have it (the passcode itself never crosses the network). A computer
  waiting to join can be given it too, and then only that show takes it.
- **Without a passcode the show network trusts your network.** Anything on the
  same network that speaks NewQ's language and says it is your primary can run
  your display computers' cues and replace their show. Set a passcode when the
  network isn't only yours (a venue's, a festival's, one with guests on it):
  then a computer obeys only a primary that proves it knows the passcode, and a
  primary sends the show only to computers that prove it or that it added
  itself. Even then, keep the show network on a network you control: the
  passcode guards commands, it doesn't hide them, and someone already on the
  network can still get in the way while your primary is away.

### Media on every computer

Every computer of the show network gets every file of the show by itself: you
never copy media by hand, and nothing waits for it.

- **It just goes.** As soon as a computer is in the show, the primary sends it
  the show's files, the ones nearest the playhead first (then those of a
  running timeline from its clock, then the other cue lists, then everything
  behind the playheads). Jump the playhead about and the order follows it,
  about once a second, without starting anything again: a file under way
  finishes, and a file put aside goes on from where it stopped.
- **Rehearsal never waits.** Each computer plays what it has. Where a cue's
  file hasn't reached a computer yet, its display shows a plain card in the
  cue's place: *Media transferring*, the file's name, how far along it is and
  about how long is left. The cue keeps its place and its length (the primary
  tells the others how long each file is), so cue lists and timelines keep
  their timing. When the file arrives while the cue is still up, it takes over
  at the right moment of the cue. A file isn't played until all of it is there
  and checked; an image sequence isn't played until every one of its pictures
  is. A sound on its way is silent until it arrives.
- **Media not found.** A file the primary itself hasn't (it was moved, a disk
  isn't mounted) can't reach anyone: its displays say *Media not found* and the
  primary's media manager lists it (*Tools ▸ Media manager…*), where it is found as ever.
- **Cards on display computers' screens.** *Settings ▸ Show network ▸ Cards on
  display computers' screens* has the two cards side by side, both kept in the
  show so every computer follows them:
  - *Show the start-up card*: the card is a display computer's name, address
    and how it stands, so you can see its screens are on and find it. *From
    start-up until the first cue* (the default) shows it until the primary
    plays its first cue; *Until the first cue, and on screens the show doesn't
    use* also keeps it on screens nothing is ever played on; *Never (black)*
    never shows it once the computer has been added to a show (a computer no
    show has added yet still shows it, or nobody could find it). Once the first
    cue has played, a screen with nothing playing is black for the rest of the
    run whatever is chosen: the card never comes back between cues, and a
    display computer that restarts mid-show comes up black as soon as it hears
    the primary. *Identify* always shows the name, screen and address.
  - *Show transfer cards on the displays*: off, a display shows black where
    *Media transferring* would be, for a show in front of an audience.
- **The library.** *Settings ▸ Media ▸ Folders to keep on every computer*: add a
  folder of content you might use (at load-in, all of it). It goes to every
  computer after the files the show uses, so a file is already everywhere when
  you reach for it, and its files are offered in the timeline workspace's
  *Files* shelf. A folder is read once: NewQ remembers what it read, so a big
  folder isn't read again after a restart.
- **Progress.** On the primary, *Settings ▸ Show network* has every computer's
  progress by bytes (percent, what is left, the rate, about how long), files no
  computer has, its free disk and what the next copy needs, and all the
  computers together at the top. While anything is copying the primary's status
  bar says so: playback may be less smooth meanwhile (it is a notice, never a
  lock). A computer whose file hasn't arrived is marked in the cue list (⏳,
  red when it is the computer that shows that cue's display; hover for which
  computers and how far along). Each computer's own page and status bar show
  its own progress.
- **Versions.** Change a file on the primary and the others get the new one.
  By default each computer keeps the last five versions of the show's media, so
  going back to an older show needs no copying. A computer short of room can be
  set from the primary to *Replace* (only the newest is kept), or to replace
  only very large files; the setting is kept on that computer. *Verify* reads
  every file a computer holds again and copies a damaged one again.
- Where it is kept: the `media` folder beside the log on each computer.
### Playing together

- **One clock.** Each computer keeps the primary's clock, asking it for the time
  several times a second. The primary's page says how far each computer's clock
  may be off (*clock ±0.05 ms* on a good wired network; on one computer, as when
  trying it out, it is the noise of the computer itself). Until a computer's
  clock has settled (a second or so) it starts nothing new, and says so; while
  it isn't settled the page says *not locked* rather than a figure. A computer
  asks the primary for the time at the port the primary's connection gives,
  whatever else answers with its name. If a computer's clock turns out to be a
  long way off the primary's (a quarter of a second or more, before it has
  settled), it is put right at once rather than run fast or slow for minutes to
  catch up, and what plays on that computer carries on from where it is.
- **Everything at the same moment.** Whatever you do on the primary that changes
  what plays (GO, firing, stopping or fading a cue, Stop All, Panic, pause, a
  timeline's run, pause, stop and seek, a slide show's step, a hotkey, OSC, MIDI,
  the web remote, a clock trigger) is done on every computer at the same moment
  by the shared clock, a little after you press: 50 ms on a wired show network,
  up to 400 ms on a slow one or Wi-Fi. The primary does it at that moment too, so
  they stay together. Each computer gets ready what it will start when it hears
  of it. The trial on simulated networks found every computer within one frame
  of the others (at 60 frames a second) through starts, seeks and pauses; what
  each display shows can still be up to one refresh apart, since displays don't
  refresh together without genlock hardware.
- **The show.** Every change made on the primary goes to the other computers a
  moment after you make it (the whole show, so nothing is missed), and to any
  computer that joins. What plays there carries on through it. A follower keeps
  the last show it was given and starts with it.
- **Catching up.** Several times a second the primary says what it is playing.
  A computer that differs (one switched on late, restarted, or that missed a
  message) puts itself right: it starts what it lacks part way in, at the right
  place, stops what the primary isn't playing, and moves a timeline's clock that
  is off by more than a frame. It waits to see a difference twice before acting,
  so a moment's delay is never mistaken for one. If the primary can't be
  reached, the others play on by their own clocks and pick up again when it is
  back. A group that plays its cues in order is caught up as what is playing,
  not as a group: what it plays next reaches the late computer the same way.
- **Only the primary sends, listens and records:** send cues (OSC, MIDI,
  projectors, network messages, programs), MIDI timecode out, OSC/MIDI/web
  remote input, clock triggers, Send out (streams and recordings). Nothing fires
  twice.
- **Sound** plays on the computers its audio output is given to; one given to
  no computer plays on the primary only. Two computers playing the same sound in
  one room will not be sample-locked.
- **Cameras.** A computer plays a camera cue only if it has that camera (a
  capture card in each display computer); otherwise it shows nothing for it.
- **Display computers** have no control window. Every monitor they have becomes
  an output window at start-up. Ctrl+Q (Command-Q on a Mac) on one quits NewQ there. From start-up until the
  primary plays its first cue, a quiet grey card says its name, its address, who
  runs the show and how it is getting on; after that a monitor with nothing
  playing is black. *Identify* from the primary shows the name, screen number
  and address on black on every monitor for a few seconds. A change
  of role takes effect at once (the control window closes or opens again);
  *Restart* on the primary's row starts NewQ again on that computer.
- **Backup computers** follow like any other computer and show the show, the
  playheads and what is playing, with their controls locked. Give a computer the
  *Backup* role from the primary's row (several can be backups). Its window has
  a **Take control** button beside *Leave the show network*, and says when the
  primary has gone quiet ("The primary (Booth) has not been heard for 12 s").
  *Take control* (and one more click, *Yes, take control*) makes the backup the
  primary: what plays carries on without a jump (the clock the computers share
  carries on with it), every computer follows it, and the old primary, if it is
  still there or comes back, becomes the backup and locks. Sends, OSC, MIDI,
  timecode, the web remote, clock triggers and recordings move to the new
  primary; so do sound outputs and displays given to no computer in particular
  (one given to a named computer stays with that computer). A sound output
  given by name to the old primary stays with it too (it may still be there,
  with the sound system plugged into it): the new primary's status bar and its
  *Show network* page say so, and *Play it here instead* gives it to the new
  primary in the old one's place (the other computers given it keep it). The
  page also says when an audio output is set to a sound device the new primary hasn't
  (the old primary's): it plays nothing there until one is chosen under
  *Settings ▸ Audio outputs*. The new primary
  sends the media from its own copy: a file it hadn't finished copying shows a
  *Media not found* card on it (its page says how many), while the computers
  that have it play it and send it on. The show it runs is the one the old
  primary last sent: it isn't saved on the backup, so *Save* asks where to keep
  it. Taking control is by the operator's press unless automatic takeover is on.
- **Automatic takeover** (*Settings ▸ Show network ▸ Automatic takeover*, off
  unless ticked; saved in the show, so every computer has the same setting): a
  backup that hasn't heard the primary for the grace time (3 s unless set, 3 to
  30 s) takes control by itself, exactly as *Take control* does: what plays
  carries on without a jump and every computer follows it. It holds back while
  a display computer it hears last said it still hears the primary (only the
  backup's own link to the primary is cut), while it hears no other computer at
  all (its own cable is likely out), before it has heard the primary since
  start-up, when another backup has already taken control, when the primary
  was closed or left the show network on purpose, and when a computer that
  heard the primary went quiet together with it (the backup may be the one cut
  off, with the computers it still hears): so if the primary and a display
  computer stop together, the backup holds and *Take control* is pressed by
  hand. A display computer on the same power strip or network switch as the
  primary goes with it, so there too the takeover is left to *Take control*. **With only two
  computers** (a primary and a backup, no display computers) a pulled backup
  cable can't be told from a dead primary: the backup takes control, and when
  the two meet again the backup's control stands. The backup's banner says
  when something would hold a takeover back. After a takeover the new primary's
  status bar and *Show network* page say when it took control and why, and the
  old primary, when it returns, steps down to be the backup and says who took
  control, when and that it was automatic; the log has it too. Control never
  goes back by itself: *Take control* on the old primary does that. With
  several backups, the one first in line takes control and the others follow
  it. A computer with an older NewQ, which can't say whether it hears the
  primary, holds a takeover back.
- **A primary remembers its computers** (with their addresses) and finds them
  again after a restart, even where the network drops announcements. *Forget*
  on an offline computer's row stops looking for one that is gone for good.
- **Start at login.** Never switched on by itself: the primary's row has a
  *Starts at login* tick for every computer, and the computer itself has one
  (on its locked window's banner, or *Settings ▸ Show network*). Ticked, NewQ
  starts when the computer starts, a display computer as one (`newq --display`),
  so one in a truss comes back after a power cut; unticked, the entry is
  removed. Where it is, to see or turn it off there: on Windows, Task Manager ▸
  *Startup apps*, listed as *NewQ Display* (*NewQ* for another computer); on a
  Mac, *System Settings ▸ General ▸ Login Items*, under *Allow in the
  Background*; on Linux, `~/.config/autostart/newq.desktop`. NewQ 0.24.0 to
  0.24.2 switched it on by themselves for a display computer (and 0.24.3 kept
  it): the first time a later NewQ opens on a computer it removes any entry an
  older one left, once, and says so for a while (*Start at login was switched
  off (an older NewQ had switched it on by itself); tick it to have it back*).
  A tick set from then on is kept. (Written by NewQ itself: a LaunchAgent on a
  Mac, the Run key on Windows, an autostart entry on Linux. Only tried on Linux
  so far.)
- **The other computers' controls are locked**, with a line saying who runs the
  show; *Leave the show network* takes one out.
- **Blended pictures.** The primary warns when a computer that shares a blended
  picture (an edge blend, or a part of a picture another computer shows) is on
  Wi-Fi or its clock may be more than half a frame off.
- Test Mode is off while a computer is in a show network, except for the
  network test below.

### Limits, plainly

- **Displays refresh on their own.** NewQ chooses the same frame of a film on
  every computer for the same moment, but each display shows it at its own next
  refresh. Without genlock (hardware that makes displays refresh together) two
  projectors can be up to one refresh apart (1/60 s at 60 Hz). Film the Sync
  flash (below) to see it.
- **Sound on two computers is not sample-locked.** Each computer's sound card
  keeps its own time. Sound from two computers is for separate rooms or separate
  speakers (a booth monitor, a foyer), not for one sound shared between them.
- **The firewall** asks the first time a computer is switched on: allow NewQ on
  private networks. NewQ uses UDP and TCP ports 47820 to 47827 (each NewQ takes
  the first free one), and each computer sends media from a port the system
  chooses, so allow the program rather than single ports. On a network that
  blocks broadcasts, add computers by address on the Show network page.
- **Only the primary sends** (above): a send cue or MIDI out fires once, from the
  primary.

### Every test on every computer

On a primary with computers in step, every test of *Tools ▸ Test Mode* (the *Cue
list* and *Timeline* parts and *More ▸ Check every feature*) runs across the
show network: the test show and its media go to every computer first (the window
shows each one's progress), then the primary plays it and every computer plays
along, each measuring itself as a computer alone would be measured (memory,
processor, FFmpeg processes, the frame rate of each display, stalls, sound
dropouts) and how it keeps to the primary (clock, round trip, each GO's lead, how
far apart, corrections). While it runs the window has a line per computer: in
step or not, each display's frames a second, and anything wrong. The result has a
part per computer and one verdict; a display that draws only a few frames a
second, a computer that stalls, and a computer whose measurements never came are
each a problem, never a silent pass. Your show comes back on every computer in
every ending (done, Stop, Cancel, NewQ closed, a computer dropping out and
returning).

- **Show on** lists every screen of this computer and of every
  connected computer, grouped by computer (*All* and *None* where a computer has
  more than one). Every
  ticked screen is tested at once and shows the same picture, each in its own
  window on its own computer (so each really draws). A display computer's
  screens that aren't ticked stay black. The ticks are remembered on this
  computer; a computer or monitor that has gone is skipped until it is back.
- **On the primary only**: the debug test's recording, streaming server and send
  cues (in a show network only the primary records, streams and sends), as the
  report says. *Muted* mutes every computer.
- **The hardware decoding comparison** is about one computer's own decoding, so
  it runs on a computer alone: switch the show network off for a moment on the
  computer you want to compare.
- **Time limits**: a computer that stops answering while the test waits for it
  (30 s), all the media there but a computer not in step (90 s), media that never
  arrives (20 minutes) each end the wait with a sentence saying what was waited
  for; your show is put back.
- **What the test adds** on each computer: the screens ticked for it, a look at
  memory and processor every 2 s on a thread of its own, and a short report over
  the network every second. Nothing is drawn on the displays for the test, so the
  frame rates are what a show would get.
- A computer that follows (a display or backup computer) can't start a test: its
  window says tests are started from the computer that runs the show.

### The network test

Before a show, run the network test from the primary: *Tools ▸ Test Mode*, tick
*Network* and press *Start*. It plays one lap at *Short* (about 2 minutes), three
at *Medium* and ten at *Long* (about 20 minutes; this was the *Network soak*).
The tick is offered on a primary with at least one computer *In step*; elsewhere
it is greyed, with the reason under it. Tick *Cue list* or *Timeline* too and they
run first, as one test. No command line.

- **What it does.** It puts your show aside and plays a short show of its own on
  the screens ticked under *Show on* (with a display computer's monitor the show
  doesn't use yet given a display of its own): a Sync flash, a film with sound, a
  timeline with a seek, a pause, Stop All. First its media goes to every computer
  through the show network, and the window shows each computer's progress until
  all of it is there, and how fast it came.
- **What it measures**, on each computer: how far its clock may be off and the
  round trip to the primary (and for how long its clock was not locked to the
  primary's), how early each GO arrived (or how late), every correction it made
  to keep in step, how far what its screens show was from the primary's, its
  own stalls and late frames, and whether it is wired or on Wi-Fi. *Apart on
  the screens* compares each cue's time now by the computer's own clock with
  the primary's as its heartbeat says (allowing for the shortest recent round
  trip, and taking the least of the last five seconds' heartbeats, so a message
  that waited on its way isn't read as the screens apart), so a clock that is
  wrong shows there; *began* (also in `network.csv`) compares when cues began, which a wrong clock
  can't upset. Frames are counted at the computer's slowest screen: a
  difference shorter than one of its refreshes can't be seen on it. A
  difference seen at one heartbeat alone (a loop going round between the two
  looks) isn't counted. A computer not in step for more than three seconds at
  a stretch (or comparing nothing while the primary played, as after a lost
  command) is a problem.
- **The answer**, per computer, in plain words: *In step: worst 0.4 frames apart
  over 2 min*, or what went wrong (*Late commands: 3 of 40 arrived after their
  time; use a wire*, *Clock error up to 6 ms: Wi-Fi*, *clock not locked to the
  primary's for about 2 min*, *dropped out of the network for 12 s*), and one
  verdict for all. Each problem is said once. *Use a wire* is said only to a
  computer that isn't wired. It says too what software can't see (the
  displays' refresh, sound between computers).
- **Your show comes back** on every computer at the end, after *Stop*, and to a
  computer that dropped out once it is back.
- **Send the zip.** The test makes one zip (*Show the zip in its folder*): the
  report, `network.csv` (every computer's measurements twice a second),
  `events.log`, this computer's log, and **each computer's own log** since the
  test began, as `computers/<name>/newq.log` (one per computer for the whole
  test, however many parts; two computers of one name get a short id after
  it; the report names it, and the window says whose did not come back). A display computer makes no
  zip of its own: everything comes back to the primary's, so that one file is
  all there is to send.
- **The Sync flash: see it with your own eyes.** The test starts with it, and
  shows it again later: a big frame number, a yellow bar stepping along a row of
  sixty slots, one slot a frame, and a white flash at the start of every second,
  on every display at once. Film two displays together with a phone in
  slow motion. In any one frame of the video, the two numbers should be the same,
  or one apart (that is the refresh, above); the bars should be in the same slot
  or the next. Two or more apart is worth sending with the zip.
- **Load the network on purpose.** *More ▸ Load the network while testing* (Off,
  *Light* about 50 Mbit/s, *Heavy* about 400 Mbit/s, or *As fast as it goes*)
  streams made-up bytes both ways between the primary and each computer, on a
  connection of their own, for as long as the test plays: the same strain as a
  big file copy over the network during a show, but nothing is downloaded or
  saved. It applies to every test that runs across the show network, so run
  once with it and once without and compare the round trips and late commands.
  The running window shows the rate with each computer now; the report says
  whether it was on and how much went each way (MB and the average Mbit/s per
  computer), or that a computer never connected for it (an older NewQ, a
  firewall). Greyed, with the reason, without another computer in the network;
  remembered on this computer, off unless chosen. Any trouble just stops it,
  with a line in the log.

## Timelines

A *Start all together* group is a **timeline**: each cue in it (a *clip*) starts at
its pre-wait on one clock, and the group can be paused, run on, stopped and moved
about on that clock.

**Making one.** Make a group and set it to *Start all together*, or, with the
Timeline pane open and no timeline chosen, click **New timeline group**. Add cues
to it as to any group (a cue added while the group is selected goes inside). A
group made this way has *Clips at opacity 0 wait for their fade-in* and
*Overlapping clips crossfade* ticked (see below); a group from an older show has
them off and plays as it always did.

**A timeline cue list.** A whole cue list can be a timeline, with a tab of its
own: *Cue ▸ New timeline*, or **+ ▸ New timeline** at the end of the list tabs.
Right-click another list's tab for *Make this list a timeline* (a list with groups
in it can't be one; its cues become clips at their pre-waits) and *Make it a plain
cue list* to go back. The main list is always a plain cue list.

- Its tab (🎞) shows the tracks editor in the cue list's place, full size, in both
  interfaces. *Cue rows* above it shows the same cues as rows, to number, name and
  arm them (with the Timeline pane open, the tracks are then under the rows, and
  the tab opens on its rows); *Tracks* goes back.
- Cues added while it is the tab you are working on become clips at its playhead:
  files dropped on the window (on a track: where they are let go), cues from the
  Cue menu, and cues pasted or moved into it from another list (as far apart as
  their pre-waits were). Several files go one
  after the other where their lengths are known. A picture goes on the top picture
  track with nothing on it at the playhead, or on a new layer above the others, so
  nothing is replaced; a sound on the first sound track; fades, stops and control
  cues on the Cues track. A still, a text or a shape is held for 5 seconds (trim it
  to the length you want). Groups don't go into a timeline list (moving, pasting or
  making one there is refused).
- **GO** on it runs the timeline from its playhead, carries it on at a pause cue,
  and does nothing while it runs or once it has played to its end; it never fires
  anything in another list. The transport says so: *Run …*, *RUNNING · next pause
  in 0:12.0* (or *ends in …*, or *loops back in …*) with *GO does nothing until it
  pauses*, *Continue …* and what comes in next, *Finish this pass and continue …*
  while a section loops, *… is at its end* (until a clip is put after the playhead
  or the playhead is moved). The web remote says the same. The new interface's header says the
  same, and its Operator view adds the run's state and clock. Pause (P) and Stop
  All work as everywhere; Stop All leaves the playhead where it was.
- In a show with *A picture replaces only what is on its own layer* off (one from
  NewQ 0.18.0 or older), the tab says that the tracks don't keep pictures over each
  other and offers to turn it on; nothing changes until you click it.

**The tracks editor.** Double-click a timeline group in the cue list (or click
*Open in timeline editor* in its inspector, or *Window ▸ Timeline*; while its tracks
are in sight the inspector says so instead, and a Timeline pane hidden behind another
tab is brought to the front by the button) to see its tracks: a row per display and layer ("V1 · Layer 0"), a row per audio output
("A1"), and a *Cues* row for the control, fade and stop cues. It is a pane under
the cue list (it can be popped out like the others); in the new interface it is a
panel above the inspector (*Close timeline* puts it away). Each clip is a bar from
its start to its end, with ramps for its fade-in and fade-out, and badges: 🔁 it
loops, ⏩ its speed is keyframed, 🔊 a video with sound, ∞ it has no end of its
own, +2 it is also shown on two more displays, ⚠ see *If a clip runs out* below
(and the warnings further down). A dimmed bar is disarmed. A sound clip shows its
waveform. Where a clip comes in over an earlier one on its track, the overlap is
drawn as a crossfade (an X, "crossfades in 2 s").

**Pane or workspace.** The tracks can open in a **workspace** of their own
instead: *Settings ▸ Interface ▸ Timeline editor*, the *Workspace* button at the end
of the tracks' toolbar, or *Window ▸ Timeline opens ▸ as a pane / as a workspace*
(a choice of this computer, in both interfaces). The workspace takes the place of
the cue list and the panes (in the new interface it is the *Timeline* view, next to
Editor, Operator and Patch) with the tracks across the whole width, the picture of
a display and the bin on the left, and the inspector of the picked clip on the
right, its timeline rows (*If it runs out*…) at the top. **◀ Back to cue list**
puts it away; *Show as a pane* goes back to the pane for good. Double-clicking a
timeline group, *Window ▸ Timeline* and going to a timeline list's tab open it
(the tab then keeps its cue rows, and its *Tracks* button opens the workspace). The
**bin** under the picture has three shelves. *New* has new clips (a file to choose,
text, shape, camera, live sound, fade, send, pause): click one to put it at the
playhead, or drag it onto a track to put it where you let go (a still, a text or a
shape is held for 5 seconds, wherever on a timeline it is made). *Files* are the
files the timeline plays (drag one onto a track for another clip of it), and *Clips*
its clips in time order (click to pick one). Drag the line between the picture and
the bin to give either more room. In
show mode it edits nothing, as elsewhere; the transport works. While the settings
are open in the classic interface they take its place.

- Drag a clip to move it in time, or up or down onto another track of its kind
  (a picture onto another layer or display, a sound onto another output); while it
  moves, an outline stays where it was. Ctrl-click and Shift-click pick several, as
  in the cue list, or drag a **rubber band** over the empty part of the tracks
  (Ctrl or Shift held adds to what is picked); dragging one of the picked clips
  moves them all. Drag a clip's end to trim it (with several picked, their ends
  move as far). Drag the small square at a clip's top corner to set how long it
  fades in or out (a picture that cut in then fades in). Moves snap to clip edges,
  fade-outs, markers and the playhead (the *Snap* button, or hold Alt while
  dragging to place freely). Each move or trim is one undo step.
- **Split:** Ctrl+K (Cmd+K on a Mac), the toolbar's *✂ Split* or the clip's menu
  cuts the picked clips (with none picked, every clip under the playhead) in two at
  the playhead; *Split here* in the menu cuts at the spot you right-clicked. The
  second half takes up where the first stops (its content, speed and keyframes); a
  fade cue stays aimed at the first half, and the second starts visible. A sound
  split in two may click or leave a tiny gap at the join, since each half starts on
  its own (the status bar says so). A looping clip isn't split.
- **Delete:** Delete (or the clip's menu) takes the picked clips off and leaves
  their gap; **Shift+Delete**, *Ripple delete*, or Delete with the toolbar's
  *Ripple* on, moves the later clips on their tracks up to close it (and the
  markers too when every track rippled). The keys act on the editor you last
  clicked in, or the one under the pointer; with cues that aren't clips of the
  timeline picked, Delete deletes cues as in the cue list.
- **Copy, cut, paste, duplicate:** Ctrl+C (Cmd+C on a Mac) copies the picked
  clips; Ctrl+X cuts them (Shift, or *Ripple*, closes the gap); Ctrl+V pastes the
  copied clips at the playhead, each on the track it came from and as far apart as
  they were (a fade, stop or control cue among them aims at the copy of its clip);
  Ctrl+D puts a copy of the picked clips just after them. Each is one undo step.
  As with Delete, the keys are the editor's when it holds them and what is picked
  is its clips (or nothing, for a paste).
- **Adding clips:** right-click an empty spot of a track for a new clip there: a
  video, image or sound file (a file dialog), a text, a shape, a camera or live
  sound. Files dropped on a track become clips where they are let go (a sound
  dropped on a picture track goes to a sound track). The *Cues* track's **+** adds
  a pause, a Stop timeline, a fade, a send or a wait cue at the playhead; its
  right-click menu adds them where you click.
- **Tracks:** *+ Track* in the toolbar adds an empty picture track (a layer above
  the top one) or sound track. Right-click a track's name (or an empty spot on it)
  to remove it when it is empty, or to move a picture track up or down: its clips
  and the next track's swap layers, so they go on top or underneath.
- **Speed and opacity lanes:** tick *Speed lane* or *Opacity lane* in a clip's
  menu for a lane under it: the keyframe line across the clip, with the value at
  the playhead (and for speed, the clip's length) in the lane's name. Double-click
  to add a key, drag a key to move it (the clip's bar follows as you drag: faster
  is shorter; keys at 0 before the opacity rises are its lead-in), right-click a
  key to take it out; the last one going leaves a steady value. The × closes the
  lane. Both are drawn on the timeline's own time, but they follow different
  things: **speed keys follow the clip's content** (through a free-run pause the
  content plays on, and so do they), **opacity keys follow the timeline's clock**
  (at a pause they stand still, so a ramp after a pause cue waits for GO). A clip's
  own fade-in and fade-out stay the slopes at its ends.
- **A clip on several displays** (its *Also on* displays) lives on its home
  display's track with a "+N" badge (hover for the displays), and a hatched ghost
  of it is drawn on the same layer's track of each other display; clicking a ghost
  picks the clip. Dragging the clip onto another display's track makes that its
  home.
- **Warnings (⚠):** a clip left to end if a pause in it outlasts it (*If a clip
  runs out*); a clip at opacity 0 that no fade cue raises ("waits for a fade cue":
  it never starts); and a clip that waits for its fade-in and enters by a Cut over
  another clip on its track ("cuts the clip under it": the one under goes at once
  and this one fades up from nothing; give it a fade-in transition or a higher
  track).
- Ctrl+wheel (Cmd on a Mac) zooms around the pointer; the wheel scrolls; *Fit*
  shows the whole timeline. **While the timeline runs the view follows the
  playhead:** when it passes nine tenths of the way across, or is out of sight (a
  jump, a loop going back, or you scrolled away), the view turns the page so it is
  a tenth in from the left. You can still scroll and zoom while it runs; nothing is
  moved while you hold a drag (a clip, an edge, a key, a marker or the scroll bar),
  and it catches up when you let go. Stopped, paused or parked, the view stays where
  you put it. Settings ▸ Interface ▸ *Timeline editor* (at the top of the page)
  can instead keep the playhead in the middle while it runs, the tracks creeping under it (near the start and the end
  the view stops and the playhead moves off the middle; a scroll of yours while it
  runs is undone, a zoom works around the playhead). The choice is kept for this
  computer. A thin bar at the right shows there are more tracks
  than fit; a lane you open is scrolled into view. On a narrow pane the toolbar
  takes two rows. The pane (or the new interface's panel) can be made taller by
  dragging its edge.
- **Markers:** *+ Marker* adds one at the playhead. Drag its flag to move it,
  double-click it to rename it, right-click for *Add Pause cue here*, *Jump here*
  and *Remove marker*. A flag's name is cut short ("…") where the next flag is
  close, and hovering it (or clicking it) shows it whole. Markers at the same time,
  or too close to tell apart, are one flag with a count ("×3 Chorus"): its tooltip
  lists them, and each click picks the next one, which the flag then shows and a drag
  moves.
- **The Cues track zoomed out:** each cue's name gets the room up to the next cue
  and is cut short with "…" to fit, or left out where there is too little room (the
  marker stays). Hover a cue's marker for its whole name, number, time and what it
  does; the cue under the pointer and the picked ones show their names whole, on
  top. Cues closer together than a marker's width (or at the very same time) are
  one marker with a second one peeping out behind it and "×2" before the name: its
  tooltip gives a short line for each (number, name, time and what it does; past
  eight, the rest are counted), and each click on it picks the next of them (zoom in to
  part them, unless they are at the same time). A marker flag of several on the
  ruler lists its markers the same way.
- Right-click a clip for *Pause before this clip comes in*, *Pause before this clip
  fades out*, *Split at the playhead*, *Split here*, *Delete*, *Ripple delete*, its
  lanes, *Freeze clip* and *Resume clip*.
- Editing is locked in show mode and while a test runs; Run, Pause and Stop still
  work.

**Running it.** GO on the group runs the timeline from the top, and the toolbar's
*Run* from where its playhead is (**Space** plays and pauses the timeline whose tab
you are on, or whose tracks editor you last clicked in: running, it pauses as *Pause*
does; anything else, it does what GO does to that timeline, so at a pause cue it
carries on, in a loop it leaves the loop, and stopped it runs; **0** is always GO); the red playhead follows the clock and the toolbar says *Running · next pause
in …*. The toolbar's *Pause* holds every clip where it is (live cameras and live
sound stay live) and *Run* carries on; *Stop* fades out what the timeline plays over
3 seconds (picture and sound) and leaves the playhead where it is: press it again
during the fade to cut at once, and GO or *Run* during the fade starts the timeline
again over the fading picture. While a timeline waits for GO (at a pause cue, or
parked), the main transport says what GO will do, "Continue …" and what comes in
next on it, instead of naming the next cue in the list; so do the new interface's
header and Operator view and the web remote.

**Pause cues.** A *Pause timeline* control cue on the timeline stops its clock when
the clock reaches it: nothing later starts until **GO**, which runs the timeline on
from there (the toolbar says what GO will bring in, "GO: crossfade to …"). What a
pause does to what is already playing is its *Freeze* choice:

- *Nothing: content runs on* (a **free-run** pause): only the clock stops; clips go
  on playing or looping. A transition timed after the pause (a crossfade, a fade
  cue, a clip's fade-out, a keyframe ramp) waits for the GO and then takes its full
  time. A fade already under way when the clock stops (a fade cue, a clip's
  fade-in, a crossfade, a dip, a fade-out as a clip runs out, a fade cue's matrix
  crosspoint levels) waits too, where it is, and finishes after the GO. A fade you
  start by hand (the active panel's fade-out or stop) or by a cue outside the
  timeline still runs. A clip frozen by its own *Pause* keeps following its
  opacity, position and effect keyframes with the timeline's clock.
- *Everything (pause on a frame)*: every clip holds its frame and its sound stops.
- *These clips*: only the ticked clips hold; the rest run on.
- *Live inputs freeze too* (for the last two): a camera or NDI source holds its
  last frame and live sound goes quiet; off (the default) they stay live, so a
  frozen picture can have a live camera over it.

**Play a section again until GO.** Tick *Loop: Play a section again until GO* on a
pause cue and choose where the section starts (*Section from*: a time, a marker or
a clip). When the clock reaches the cue it jumps back there and plays the section
again, round and round, everything in it together, until **GO**: GO lets the pass
that is playing finish and the timeline carries straight on past the cue (the
intro, a looping middle, the ending). Tick *On GO: Leave the loop at once* to go
on the moment GO is pressed instead. The toolbar says *Looping · GO continues*,
then *Looping · last pass, then on*. The jump back is not sample-accurate (the
clips are started again, or jumped, at the section's start): for a bed of sound
that must not break, set the sound clip itself to loop. A loop pause is blue on the
Cues track with 🔁, and its section is shaded on the ruler and the Cues track, with an
arrow back to where it starts; since the clock never stops there, its inspector
doesn't ask what it holds.

The other timeline control cues: **Run timeline** (from its playhead, or from a
point you choose), **Stop timeline** (fades out what it plays over its *Fade out*
time, 3 seconds unless you set another, 0 for a cut, leaving the playhead; a second
Stop during the fade cuts at once), **Jump in timeline** (moves the playhead to a time, a marker or the start
of a clip). Each acts on its own timeline, or on another you pick. A clip's own
*Pause* and *Resume* control cues (and *Freeze clip*) hold just that clip while the
clock runs on.

**If a clip runs out** before the timeline moves on (a free-run pause inside it
lasts longer than the clip): *If it runs out* in the clip's inspector chooses
**End** (the default: it fades out over its own fade-out, or the 2-second default
fade if it has none, or the time you set; 0 is a cut), **Loop** (round again from
its in point, pass after pass, until the timeline ends it; the next pass is got
ready ahead so it follows on) or **Hold** (its last frame; a sound goes silent).
The editor marks such a clip left on End with ⚠. (A loop-section pause doesn't
count: the clock never stands there.)

**Overlapping clips crossfade.** On a timeline with this ticked (new timelines
have it), a clip that comes in while an earlier clip on its track (a picture on
the same layer of a display they share, a sound on the same output) is still
playing crossfades over it for as long as they overlap, picture and sound, and
the earlier one doesn't fade out on its own as well. A clip wholly inside another
doesn't, and one that dips keeps its dip. Clips that butt up against each other
on a track follow on without a frame of black between them: the first is kept up
until the next has its first frame.

**Clips at opacity 0 wait for their fade-in.** On a timeline with this ticked, a
clip that is invisible when the clock reaches it (opacity 0, or opacity keyframes
that start at 0; a sound at silence) doesn't start its content until it begins to
fade in, by its own keyframes or by a fade cue, so the viewer sees it from its
first frame. The editor hatches the wait before it; a clip waiting for a fade cue
that never comes says so. A clip the run is waiting on right now is hatched in
blue. To have a clip rolling unseen from its start instead, tick *Already running
when it fades in* in its inspector.

**Moving the playhead.** Click or drag on the ruler: where you let go, the timeline
is **parked** there, with the picture at that moment on the displays and the sound
ready, and the toolbar says *Parked*. The picture changes all at once: what was up
stays (a video on the same clip is jumped where it is) until everything at the new
place is ready. A Jump cue does the same, and what it lands in is got ready ahead
of it. *Run* or GO plays on from there. (A click at
the very start shows the first frame.) If something else moves, runs, stops or pauses
the timeline while you hold the playhead (a remote, a key, a cue, GO), your drag gives
way: its playhead goes, and letting go does nothing. In show mode the ruler of a timeline group
is locked, since parking puts its picture on the displays; the ruler of the timeline
list you are working on stays free, as the operator's way to cue it.

**Keyframes on a timeline.** A clip's opacity, position and effect keyframes follow
the timeline's clock, so they stand still at a pause and go on from the GO, even
while the clip's content plays on. Its speed keyframes follow its content.

**A picture on several displays.** *Also on* in the inspector of a picture, video,
text, shape or camera cue (with more than one display) ticks the other displays it
is shown on too, besides its own *Display*: the same picture, effects, position and
keyframes, on the same layer. The cue list shows it as "Display 1 +2". Picking
several cues and ticking a display gives them all the same choice (a cue's own
display is left out of it). Each display is its own: a cue that comes in on one of
them replaces (or crossfades) it there only, and it stays on the others; it ends
when it is gone from all of them. Its sound plays until it has gone from the last
display it is fully on, then fades with it. A fade or Stop cue acts on it
everywhere. Text and shapes are drawn at the size of its own display and stretched
on the others.

**From a remote:** timelines take OSC (`/timeline/<name>/run`, `pause`, `stop`,
`jump` and more), the web remote has a transport for each, and OSC feedback tells
a controller each timeline's state and clock and what GO will do (see *Remote
control* and *OSC feedback*).

A show that uses the timeline control cues (Run, Pause, Stop, Jump timeline) does
not open in NewQ 0.20.3 or older.

## If NewQ crashes or won't start

NewQ keeps a log. It is in `%LOCALAPPDATA%\NewQ\newq.log` on Windows
(`~/Library/Logs/NewQ` on a Mac, `~/.local/state/newq` on Linux, where it also
goes to the terminal); the log of the run before is kept as
`newq.previous.log`. It records the displays and graphics card it found. If
NewQ crashes it writes what went wrong, where, and a backtrace to
`newq-crash.log` in the same folder, and on Windows shows a message with that
path. Please send that file (and `newq.log`) when you report a crash.

**How much the log says.** *Settings ▸ This computer ▸ Logs and recovery ▸ Log detail* chooses
it for this computer (it is not part of the show), and the change is used at once, with
no restart:

| Level | What is written |
|---|---|
| Errors only | what went wrong |
| Warnings | and what looked wrong: a stall of the main loop, a cue that failed, a late start, a device or stream lost |
| Normal (the default) | and what the show did: each GO, remote commands, output windows opening and closing, devices plugged in and pulled out, streams and the streaming server starting and stopping |
| Detailed | and each cue starting, playing, fading and ending, every FFmpeg started (with its whole command line and how long it took to start) |
| Everything | and the small steps: each cue being got ready and let go, each FFmpeg gone, running timecode |

Every line has the time to the millisecond (this computer's own time), the level, the
thread and the part of NewQ it came from:
`2026-11-11 19:14:03.250 WARN  [output-render] render: waiting for a frame took 140 ms`.
Use *Detailed* when you are looking for a fault and put it back afterwards: it writes a
great deal during a show. For a single run, `NEWQ_LOG=debug` in the environment does the
same without touching the setting (`error`, `warn`, `info`, `debug`, `trace`; parts can
be given their own, as in `NEWQ_LOG=info,newq::engine=trace,wgpu=debug`). The graphics
and window libraries NewQ is built on are kept a step quieter than NewQ itself. The log
can't grow without limit: at 20 MB it is put aside as `newq.earlier.log` and begun
again, so a show that runs for a week uses at most 40 MB (and the last run's log is
still there beside it). It is written by a thread of
its own, so a slow disk never holds the show up; if lines ever come faster than the disk
takes them they are dropped and the log says how many.

**Nothing is left running behind NewQ.** On a Mac and on Linux a small watcher
(`newq --reap`, a second copy of NewQ that does nothing else) is told each FFmpeg and
streaming server NewQ starts. If NewQ ends in any way, a crash or a forced quit
included, the watcher ends whatever is still running, so nothing is left holding a
camera or a processor. Should the watcher go at the same moment (a logout, say), the
next NewQ you start ends what was left. Only programs NewQ itself started are ever
ended: an FFmpeg you or another program started is never touched.

**A fault in one part does not end the show.** If a part of NewQ meets
something it did not expect while a show is running (a panic, in the
programmer's word), that part's work is dropped for the moment and everything
else carries on: the main loop comes round again, the cues keep playing and
the displays keep their pictures. A display whose drawing stopped is started
again by itself within two seconds, a cue whose sound or picture reader failed
ends with a message instead of hanging, a stream that stopped is retried, and
the controls let go of what was selected and draw again. The status bar says
what happened (*Drawing a window met an error and carried on: …*) and the
report is in `newq-crash.log` as before; the same fault happening again and
again is written out twice and then only counted, so it cannot fill the disk.
Only a failure to start at all (no graphics card, no main window) closes NewQ,
with a message saying why.

**The splash screen.** While the main window is being made ready (the graphics card is
set up first, which takes a moment) a small window with the logo and the version is
shown in the middle of the main display. It stays about two and a half seconds, longer
only if the main window is slow, and goes by itself; a click or a key sends it away
sooner. It is drawn on the processor, so it doesn't wait for the graphics card. Set
`NEWQ_NO_SPLASH=1` in the environment to start without it.

If the displays are what stops NewQ starting, run it with `--main-window-only`
(or set `NEWQ_MAIN_WINDOW_ONLY=1`): every display then stays in the main window
and no output windows are opened, so you can open the app and set up the
displays from the *Displays* page of the settings.

## Test Mode: try this computer before the show

*Tools ▸ Test Mode…* plays a show of its own to find out how this computer copes, then puts
your show back exactly as it was. Nothing to type. The window asks, top to bottom:

- **Length**: *Short* (a few minutes), *Medium* (about an hour) or *Long* (about 8 hours,
  overnight). Each item says how long it takes with what is ticked, and the line under the
  ticks says what will run (*Cue list, then timeline, then the network check: about 4
  minutes*). *What does this do?* opens a few words on each part.
- **Test**: *Cue list*, *Timeline*, *3D stage*, *Network*, *Ceiling*, any of them. Ticked
  together they run one after another (in that order) as one test. *Ceiling* (below) runs on a
  computer alone: it is greyed in Show mode and with the show network on, and says why; a tick
  left from before is then left out of the test, and the other parts still start. *3D stage* (below) is ticked by itself
  when your show has a projector or a display that shows the stage, and not otherwise; it isn't
  remembered. *Network* can be ticked only on the computer
  that runs a show network, with another computer in step; otherwise it is greyed and the
  line under it says why. In a show network the cue list and timeline play on every
  computer too, and the window says so.
- **Show on**: a tick per monitor (never the one the main window is on), grouped under each
  computer's name in a show network. Opening the window with none ticked ticks them all;
  *Start* needs at least one. With only the main window's monitor, the test shows in its
  Preview pane.
- **Sound**: the device the test plays on (your show's own audio outputs unless you choose
  one) and *Muted*.

Then *Start*. *More* holds what is rarely needed: *Download real films and pictures* (on
unless you untick it; *Where from?* names the sources), *Heavier load for the graphics card*,
*Load the network while testing* (in a show network: the network test, above),
*Check every feature* (the debug test, below) and *Compare hardware decoding* (below). The
window remembers the length, the ticks, the monitors and the sound on this computer.

At *Medium* and *Long* the time is the whole run's: the network part plays 3 laps (Medium) or
10 (Long), and the cue list and timeline parts share what is left of the hour or of the eight
hours.

**Several parts, one test.** While it plays the window says *Part 2 of 3: Timeline*. The result
gives the overall verdict first, then a section per part: its verdict, each computer's line
(its figures folded under it) and what it found (folded). Your show is put aside once, before
the first part, and back once, after the last: also when you stop it, when a part can't go on
and when NewQ is closed. A part stopped or failed ends the run; the parts after it are listed
as not run. The one zip has one `report.txt` and one `events.log` with a section per part; a
file two parts both wrote has the part's name in front (`cue-list-stats.csv`,
`timeline-stats.csv`). Across a show network each computer's own log is in it once, for the
whole test: `computers/<name>/newq.log`.

### Find the ceiling: how much can this computer play?

Tick *Ceiling*. It steps the load up on this computer until it can't keep up, and says where:
more and more layers of video (1080p, then 4K; H.264 and Hap, and the codecs your show itself
uses where this computer's FFmpeg can make them: H.265, ProRes, DNxHR, MPEG-4, MPEG-2, Motion
JPEG, VP9), then more sound channels (sounds of 8 channels each). Each step is held long enough
to judge (every layer playing, 3 seconds let go by, 6 seconds measured). A step fails when
frames are late on a display, frames are dropped, decoding falls behind, the main loop stalls
or the sound drops out. The steps double (1, 2, 4, 8…) until one fails, then halve the way back
to the last step that kept up. The result reads like *This computer kept up with 6 layers of
1080p H.264 (7 dropped frames) and 3 layers of 4K Hap; at 4 layers of 4K Hap frames were late
on a display*, with a sentence for each kind under it.

It then compares your show's heaviest moment with that: the most video layers your cues put on
one display at once (a GO with its auto-continues, a group that starts its children together,
a timeline's clips by their times, each from its in to its out point at its speed, on top of
loops still playing that nothing replaced or stopped; a cut, crossfade or dip replaces what it
covers, in the same GO too), their sizes and codecs (a picture smaller than 1080p counts for its pixels: a 640x360 clip is a
ninth of a 1080p layer), and the most sound channels at once. It is an estimate from
the cues: a clip that doesn't loop is taken to have ended by the next GO. Near the ceiling
(over 80% of it) or over it is a problem in the result; a codec it couldn't make a clip of is
said, not compared. Where the ceiling is only a lower bound (a kind that never failed, or the
time ran out before the steps between the last good and the first bad were tried) the result
says what was measured and what the show needs, as a note: over it isn't proven.

At most 10 minutes, making the clips included; the time is shared between the kinds, and a kind
the time ran out on says what it learnt (*kept up with 4 layers at least*). The clips are made
from the test film on this computer the first time (nothing else is downloaded; the 4K Hap clip is
about half a gigabyte) and kept for next time. Hardware decoding is on or off as *Settings ▸ This computer
▸ Decoding* has it, and the report says which. Each layer plays the same clip filling the
display; a 4K clip on a smaller display is decoded at 4K and scaled down, as a show's would be.
With no monitor ticked the steps judge decoding, dropped frames and stalls, not late frames on
a monitor. *Stop the test* keeps what was found so far. The zip has `ceiling.csv` (a row per
step: how many, what was measured and why it failed), `report.txt`, `events.log`,
`stats.csv` and `system.txt`. Only tried on a software graphics card (lavapipe, under Xvfb);
the steps and the judging were tested with made-up numbers.

### Check every feature (the debug test), and one file to send

Under *More*. About two minutes. It cuts its clips and pictures from the same free film and NASA
pictures the longer tests use (the Sintel trailer and three Apollo photographs, about 12 MB,
downloaded once if *Download real films and pictures* is ticked; otherwise it makes plain ones
on this computer with FFmpeg), plays a show that uses every kind
of cue, one part at a time, and checks that each part *did what it should*: not only
that NewQ didn't fall over.

| Kind | What is played | What is checked |
|---|---|---|
| Video | a clip with sound; a loop of three; double speed; Hap (if this FFmpeg can make a Hap clip) | it started, its picture was handed to its display at full opacity, new frames kept coming, the mixer took its sound, it lasted its length and then ended; the loop went round three times; the double-speed cue runs half as long |
| Image, Text, Shape | a picture faded in and held; a title; a star | started, on its display, held its time, ended |
| Live text | a clock and a timer | both drawn, and drawn again as the seconds passed |
| Camera | the built-in `NewQ test pattern` device | live frames kept coming, and it ended when its time was up |
| Audio | a tone through a routing matrix, a fade cue (level and a crosspoint), a stop cue | the mixer took its sound; -6 dB before the fade and -30 dB after it; still playing until the stop cue, gone after it |
| Effects | a clip through blur (keyframed), vignette, sharpen, pixelate, negative; a tone through EQ, filter, compressor, echo, reverb | played through and ended |
| Slide show | three slides by themselves; three slides on GO | each slide came after the last and crossed over it; on GO each stayed until the next GO |
| Group | three pictures in order with crossfades; a clip, a shape and a text started together | order and overlap; all three on the display at once in the order of their layers |
| Transitions | crossfade, dip to black, cut | each new picture took the place of the last at the right moment |
| Fade | opacity, position and scale; then fade out and stop | 30% opacity and a quarter across after the fade; gone after the second |
| Control | load, start, pause, resume, go to, disarm, arm, reset, devamp, memo | the picture was got ready ahead; the clip stood still while paused and went on when resumed; the playhead moved; the cue was disarmed and armed again; reset stopped the clip; the endless loop ended after devamp |
| GO, wait and stop | GO on a picture that continues into a wait, followed after a pre-wait by a stop of everything | the wait lasted its second, the picture was there until the stop and gone after |
| Send | one OSC message to a socket of its own on 127.0.0.1 | it arrived |
| Timecode | a timecode cue with no MIDI output | it ran its two seconds and ended |
| Timeline | a timeline run by a Run cue: titles on one track crossfading where they overlap, a looping clip on another, a pause the clip plays on through, GO, a title crossfading in after it, a Stop cue's fade; then a timeline with the test-pattern camera, a pause that holds live inputs too, GO, a Jump cue to a marker past a title, a title waiting for its fade-in, a Stop cue that cuts | the overlap and GO's crossfade happened, both tracks were up together, the clock stood at each pause while the clip still moved and the camera's picture held, the camera was live again after GO, the jump never played what it passed, the waiting title came in 0.8 s after the other, the fade lasted and the cut didn't |
| Send out | the first display recorded to a file in the test's folder; the streaming server run on 127.0.0.1 only with the display streamed to it | the recording is read back with FFmpeg and is long enough; the server is asked over RTSP whether the stream is there |
| Load | four clips with sound and a text at once, twice round | all started and were on screen together; and the usual measurements (stalls, memory, late frames) |

Each part's clock starts when its first cue has its first picture or sound, so a slow
start of FFmpeg does not spoil the checks; the first cue not playing within five seconds
is itself a failure. Anything NewQ reports as a problem during a part fails that part.
It also checks the 3D stage: a sample venue saved as .glb and read back, a screen's model saved
as .glb, read back and put on the stage as a screen made of a model file, the screens showing
their displays' pictures (the screen made of a model among them, drawn on a graphics card), a display showing the stage while a clip plays, and the projectors'
light (a card that refuses the light passes, and says so). Without a graphics card the last two
say "not checked".
*Live audio* is listed as not run (it would open a microphone). The sound parts are not
run on a computer with no sound device, and say so. The server part is not run unless
MediaMTX is with this copy of NewQ and this computer has been allowed to run a server
(*Settings ▸ This computer ▸ Allowed here*): the test changes no settings. The show it plays has layers kept
apart, as new shows have, whatever your show's own setting is.

**Nothing leaves the computer.** The check's show is a copy of yours with the cues taken
out and with its streams and OSC feedback switched off, so nothing of yours is sent
anywhere while it runs; the only network use is that one OSC message to 127.0.0.1 and
the server on 127.0.0.1. No projector is spoken to, no program is run, no MIDI is sent.
Your show is put aside and put back exactly as for the other tests.

**One zip.** At the end (also when you stop it part way, or it could not go on) NewQ
packs `NewQ-test-DATE_TIME_full.zip` in the test runs folder, and the window shows where
it is, with *Show the zip in its folder* (Explorer or the Finder with the file selected;
its folder elsewhere) and *Copy its path*. In it: `report.txt` (the verdict, what each
kind of cue did, every check of every part, the measurements), `events.log`,
`stats.csv`, `system.txt` (NewQ's version, the system, processor, graphics card,
displays, sound, FFmpeg and MediaMTX versions), `settings.txt` (this computer's settings,
the log level, the `NEWQ_`/`WGPU_` environment), `full-check.newq` (the show that was
played), `newq.log` at the level chosen in Settings (set *Detailed* first if you are
chasing a fault), the last run's `newq.previous.log`, any part of either put aside
for size (`newq.earlier.log`, `newq.previous.earlier.log`), `newq-crash.log` if there is one, and on a Mac the
samples taken while the program was frozen. The clips it made and the recording are not
in it. **It is not sent anywhere**: attach it yourself to a message if you want someone
to look. Short, Medium, Long and the hardware decoding comparison make the same kind of
zip. Once the zip holds them, the run's loose files are removed, so the zip is the one
thing a test leaves (if the zip can't be made, the folder stays and the window offers it).

**With no window:** `newq --self-test [--out FOLDER]` plays the same check through the
show engine and FFmpeg with no window at all, against a mixer that throws the sound away
(so it runs on a computer with no sound device), prints the report, writes the same zip
and ends with 0 (passed), 1 (a part failed) or 2 (it could not run). The recording and
the server need the app's graphics and are listed as not run. CI runs it on Linux,
Windows and macOS and keeps the zip.

### The cue list part

| Length | What it plays |
|---|---|
| Short | One lap of everything (about a minute): clips at 24, 30 and 60 fps, a slide show of large pictures, layers with effects and a moving picture, a 5.1 trailer with a downmix. |
| Medium | The same lap with a second trailer through sound effects, round and round: the run that finds a slow leak. |
| Long | A longer lap with H.265, a 30 MB 10-second clip, six large pictures, more effects and a burst of twenty quick cues, for an overnight run. |

### The timeline part

The *Timeline* tick plays timelines instead of a run of cues, with
the same downloads (less the 5.1 trailer), displays, sound, mute, memory guard, report
and zip. The show is a timeline list called *Programme*, which the window's cue list shows
as its tracks while it plays, and from Medium on a timeline group, *Interval*, in the main
list after it. Nobody needs to touch anything: where a pause waits for GO, the test
presses GO after 5 seconds (through the same GO the transport has); it leaves a loop
after three passes, just after the loop has gone back so every lap is the same length.

| Length | A lap | What it plays |
|---|---|---|
| Short | about a minute, once | A title over *Big Buck Bunny* (60 fps) butted to *Sintel* (24 fps), *Jellyfish* (29.97 fps) crossfading over the overlap, the Apollo 11 picture under a caption, the Blue Marble brought up from unseen by a fade cue, a pause GO ends, a closing title and a Stop that fades it all out; the Sintel trailer's sound under it all. |
| Medium | about 2½ minutes, round and round | All that, plus a third track (a picture in the picture with speed and opacity keyframes), the Sintel trailer split in two (held over the join) and frozen by a pause that holds everything, Curiosity on Mars also on the second display (with two displays ticked; the second shows Earthrise under it), the Jellyfish looping until GO, a Jump to a marker past a part, then the *Interval* group (a still pushing in under a title, a pause, a film). |
| Long | about 3 minutes, round and round | All that, plus a 25 Mbit/s film under four pictures at once (two H.265) each with an effect, Mars blurring, the trailer's sound through EQ and reverb, Mars and Andromeda in the group, and four seeks a lap while it runs (to a marker and back, twice). |

With two or more displays ticked, the timeline part gives each display its own picture
instead of mirroring the first. What they measure, on top of the usual figures:

| Finding | Problem when | Tracked when |
|---|---|---|
| The timeline's clock against real time, over each stretch it runs on its own (no pause, seek, loop or sleep) | more than 100 ms apart | more than 40 ms |
| Clips the clock reaches: how long after their place their first frame (or sound) came | more than 0.5 s, or never | more than 0.2 s |
| Getting clips ready after a start or seek (the clock stands meanwhile) | it ran out of the 2 s NewQ gives it | it took more than 1 s |
| Lap lengths | a lap more than 2 s (or a fiftieth, if more) off the others | |

The report has a *Timelines* part (how often GO was pressed, loops left, seeks; the
clock, the clips and the cueing in figures), and `timeline.csv` in the zip has each
measurement. A clip on a sound device that isn't there isn't judged (the report notes
there was no working audio output).

**Stalls and sound dropouts, in every test.** Each time the main loop is held up for 100 ms
or more (every display's picture stands still meanwhile) and each time the sound device
reports a dropout (a buffer underrun: the sound broke up for a moment), the test writes it
in `events.log` with its time and, for a stall, what the loop was doing (the show engine,
making the pictures, the test's own measuring, drawing the window), how much of it the main
thread spent working and whether the whole program was held up. The window counts both as
the test runs, `stats.csv` has an `audio_errors` column, and the report gives a line for each
(*No audio dropouts on …* when there were none). A dropout that came with the system calling
for sound late while NewQ's mixing was quick is said so (another program or the sound
device's power saving held it up; a larger buffer may help), not put down to NewQ's mixing:

| Finding | Problem when | Tracked when |
|---|---|---|
| Stalls of the main loop of 100 ms or more | one of 250 ms or more, or more than 12 an hour (100 ms is ten frames at 100 Hz; more than one every five minutes is several an act) | any |
| Sound dropouts | more than 4 an hour, or 3 within 10 s | any |

A run shorter than a quarter of an hour is counted as a quarter of an hour. The stall
finding says how many were the test's own doing, and when most began just after a whole
minute by the clock, says that something done once a minute is behind them, not the show.
The test measures memory and processor use on threads of its own, so it doesn't hold the
show up itself.

**The previews and the 3D stage, in every cue list and timeline test.** The previews in the
main window give way when the displays start missing pictures, and the report has a
*Previews* part that says how far they had to: this computer's preview settings, the Preview
panes open when the test began (and their mode; a 3D view says whether its light was on), the
seconds the previews spent at each level (full rate, 60, 30, 15 or 5 a second, half or a
quarter of the size, paused), how often they gave way and came back, anything the previews
said on the way (*not the previews' doing, so they went back to full rate*), each display
window's new pictures and how many came late, and what the 3D stage drew (views for the
previews and for displays that show the stage, the processor time a view took on average and
at the slowest, screens drawn without their picture, views drawn without the light, restarts,
the venue read). It ends with one sentence (*the previews drew at full rate throughout and the
displays stayed smooth*). `previews.csv` has a row each time the previews changed level (when,
from and to, the worst display window's late and new pictures over the last 3 s, stalls,
what was said), and each change is a line in `events.log`. `stats.csv` ends with three
columns: `preview_level` (0 full rate … 7 paused, as they were drawn: under this computer's
own limit, paused while its previews are off), `seen_missed_permille` (the worst display
window's late pictures since the row before, in thousandths of its new ones; blank when none showed 30) and `stage_ms`
(the slowest 3D view since the row before, to 1, 2, 4, 8, 16, 33, 66 or 133 ms, and 134 for
slower than that; blank when none was drawn). What it finds:

| Finding | Problem when | Worth knowing when |
|---|---|---|
| The previews gave way | | below full rate for a second or more (the displays smooth or not, said which) |
| Giving way didn't help the displays (the previews came back) | | the previews said so |
| The displays missed pictures with the previews paused or off | more than this computer's line (5% Relaxed, 1% Strict) of a window's new pictures: the previews are not the cause | |
| The displays missed pictures and the previews may never give way | | over 5% |

The previews at full rate throughout with smooth displays says nothing. The debug test and
the decode comparison have the three columns in their `stats` files but not yet the
*Previews* part; the network test has neither yet.

**A test keeps your 3D stage.** Its screens and projectors show the test's displays in place of
yours, so an open 3D view shows the test as it plays (with fewer monitors ticked than your show
has displays, the extra projectors throw no picture), and the report says what the stage was
pointed at. With no monitor ticked, no display shows the stage during the test, so the test's
pictures are seen. Across a show network a test leaves your venue model file and your screens
made of a model file out (unless *3D stage* is ticked), so the other computers don't fetch them
first.

### The 3D stage part: does 3D cost the displays here?

Tick *3D stage*. It plays the cue list's Short lap round and round in legs of the same length
(45 s each at *Short*, about four minutes in all; at *Medium* and *Long* the legs go round
for the part's share of the time), and compares them:

1. **Previews off**: every preview held off, the baseline.
2. **The 3D view**: a view of the stage in the Test Mode window, turning slowly, drawn as any
   preview is (it gives way to the displays too).
3. **Its light on**: the projectors' light in that view (no such leg when no projector throws
   a picture).
4. **A display showing the stage**: with two or more monitors ticked, the last one shows the
   stage in place of the test's pictures (a projector on it throws nothing then); with one,
   a display with no window does, drawn for the previews only, at their pace. Across a show
   network there is no such leg: changing a display mid-test would send the show to every
   computer again.
5. **A mapped projector**: the lap is also shown on a canvas that the screens show (from the
   first leg on, so every leg draws the same pictures), and in this leg the last ticked
   monitor's display is a mapped projector's, showing the screens as that projector sees them
   (its own projector, or one added for the test if none is on it). A mapped picture is drawn
   for every frame and never gives way, so it is judged by the same line as the other legs but
   in its own words; a graphics card that won't make the lens map is a problem (that display
   stays black here). No such leg across a show network, with no monitor ticked, or when the
   projector reaches no screen. Tried only in simulation.
6. **A screen moving**: the same mapped projector, with the first screen it maps made movable
   for the leg alone and swung to and fro (a quarter of a metre each way, turned 8°), so it is
   drawn live over the mapped picture, hidden where the room is in front of it. Judged by the
   same line, in its own words; a screen that never moved is said. Tried only in simulation.

With no 3D stage in your show it uses the *Proscenium* sample with its usual screens and a
projector for each ticked monitor (two make an overlapping pair), on the test's copy of your
show only. The previews' governor starts each leg afresh, and the first 4 s of each leg aren't
measured. The report's *3D stage* part says, leg by leg, how many of the displays' new
pictures came late, how often the 3D stage was drawn and the processor time it took, how far
the previews gave way and, for a display showing the stage, how many pictures a second it
drew; `stage.csv` has a row a leg. Then one sentence (*With the 3D view open and its light on
the displays missed no more pictures than without it (0.1% against 0.1%). The previews drew at
full rate throughout.*). The holding off ends with the leg however the test ends.

| Finding | Problem when | Worth knowing when |
|---|---|---|
| A 3D leg's displays missed more than the baseline's | by this computer's own line or more (1% Strict, 5% Relaxed, 5% when the previews never give way) | |
| The graphics card won't make a mapped projector's lens map | always (a mapped display stays black on this computer) | |
| The previews gave way in the 3D legs | never | once or more, or below full rate for a second |
| The displays already missed pictures with every preview off | | over the line: that much is the computer's, not 3D's |
| The light was refused by the graphics card, projectors past the 16 the light shows | | any |
| The display showing the stage drew under half its monitor's refresh | | any |
| The 3D drawing stopped and was started again | any | |
| The venue took 10 s or more to load | | any |
| Nothing to compare (no display window showed 30 pictures a leg), or a leg in which the stage was never drawn (the previews off on this computer) | | said, so a pass is never taken for a measurement |

Never run on a real graphics card, a Mac or Windows, or with real monitors: only headless under
Xvfb with a software card, where every figure is the software card's.

**The media.** The first time, Test Mode downloads free films and pictures (the
Blender Foundation's *Big Buck Bunny* and *Sintel* and the *Jellyfish* clip, under
CC-BY, from test-videos.co.uk and download.blender.org, and NASA pictures, which are
public domain) into `test-mode/media` in the log folder. The window says how much
first (about 20 MB for Short, about 100 MB for Long) and you can untick the box. Each file is checked
against a known checksum and by decoding a few frames; a file that is missing, damaged
or can't be fetched is made on this computer instead (colour bars, tones, test
pictures), so with no internet the test still runs, just with plainer media. The
window shows each file's progress, and a note when it fell back. The credits are saved
in every report.

**Tracking, and what the window showed.** While a test runs the window shows what it has
found so far. Something that moved but is usually harmless (memory stepping up while the
show warms up) is shown as *Tracking*, in blue, with gentle words, and does not count
against the result; only a rise that goes on for the last part of a long run, and doesn't
level off, is called a problem. Everything the window shows is also written to
`events.log` when it appears and when it goes, and the report lists what came and went
(*From 31:00 to 51:00 the window was showing this, and it cleared by itself*), so what
someone saw on screen is always in the files. `stats.csv` also records the memory NewQ has
asked the graphics card for (`gpu_mb`) and, on Windows, its committed memory
(`commit_mb`), which a leak in the graphics driver moves when the usual memory figure doesn't.

**It keeps the computer awake.** While a test runs NewQ asks the system not to sleep or
switch the display off (`caffeinate` on a Mac, the system's execution-state call on Windows,
`systemd-inhibit` on Linux), and says in `events.log` whether that worked. If the computer
sleeps anyway (a lid closed, a forced sleep) the report says so as a problem, with when and for
how long: the show stops while the computer sleeps, so the laps it fell in are left out of the
lap checks and the figures around then aren't a fair measure. (On a Mac, an hour-long test took
69 minutes by the wall clock because the Mac slept and woke briefly, and one lap took twice as
long.)

**Which display.** The ticked monitors all show the same picture, in place of your show's own
displays while the test runs (in a show network, see
[Every test on every computer](#every-test-on-every-computer)). The comparison below uses them
too, and `system.txt` of each run says where the test was shown.

**Which sound.** The chosen device takes the place of your show's own audio outputs while the
test runs (your show is not changed). *Muted* plays it without a sound: everything is still
decoded, mixed and put through its effects, so it costs what it would with sound. When the run is
long enough to judge memory and nothing is rising, the window and the report say *Memory and
cache use steady during this test*.

**Heavier load.** *More ▸ Heavier load for the graphics card* adds three more
films, each with an effect, to the cue list part's layered lap, so up to seven films decode at
once. Late frames then show where the computer's limit is, and are a note, not a problem.

**Does hardware decoding help here?** *More ▸ Compare hardware decoding* (on a computer
alone) plays a wall of four 4K H.264 clips twice, about two minutes in all, with
hardware decoding off and then on. It makes the 4K clip from the downloaded film with
an H.264 encoder this computer has (x264, else the system's), measures the processor
use of NewQ and FFmpeg, late frames and the longest stall of each trial, and says
*Turn it on*, *Leave it off* or *Little difference*, with a button to apply the advice.
It also shows what FFmpeg said about the hardware decoder it chose. Your show and the
setting are put back as they were, and the numbers are in `report.txt` of its folder.

**Your show is not touched.** It is put aside in memory while the test runs and put
back exactly as it was, with its file, undo history, selection and playhead; nothing is
saved over it, and its autosave copy is left alone. A show with unsaved changes can't
start a test (save first), and the test show can't be edited or saved. If you close
NewQ mid-test it ends properly first.

**The log.** Each run has a folder `test-mode/runs/DATE_TIME_PARTS` in the log folder
(and a zip of it beside it, as above) holding `report.txt` (verdict, findings, laps, measurements, media and credits),
`stats.csv` (a row every 2 to 15 seconds), `laps.csv`, `events.log` (what the engine
said, with times), `system.txt` (OS, processor, graphics, displays, sound, FFmpeg) and
an excerpt of `newq.log`. The window shows the path while it runs and at the end, with
buttons to open the folder and copy the path. The verdict is *Passed*, *Passed, with
notes* or *Problems found*: memory, FFmpeg processes, open files or threads that keep
rising for hours, main-loop stalls, late frames, heavy audio load, laps that run late or early,
or cues that failed to start.

## Leaving a show running unattended: the soak test

A show that has to run for hours can fail in ways a short rehearsal never shows: a
slow memory leak, FFmpeg processes that pile up, a decoder that stalls once in a
thousand starts. NewQ comes with a show built to find them and a log to read in the
morning.

```sh
newq --soak --short     # a one-minute lap, to try it first
newq --soak             # the real thing: laps of about 5 minutes
```

That one command works the same on Windows, macOS and Linux (on Windows run
`NewQ.exe --soak` from PowerShell or cmd; the Windows download has no console, so it
prints nothing and the prompt comes back at once, but it is running, and the report
is in the file). It makes the test clips it needs (about
50 MB, once, with the FFmpeg NewQ already uses; a build of FFmpeg without the Hap encoder, such as Homebrew's or the one in the Mac download, gets a show without the Hap cue, and one without x264, such as the Mac and Windows downloads', gets MPEG-4 clips in place of H.264) in a `soak` folder inside the log
folder (or `--dir FOLDER`), writes the show, opens NewQ on it with the stats log on and
GO pressed after five seconds, and when you close the window writes the report (below)
to the screen and to `stats.report.txt` beside the log.

`newq --soak --mapped` (with `--short` too, if you like) plays the same show on a canvas that
one curved screen in the Proscenium sample venue shows, through two mapped projectors sharing
it. Each projector's display sends its picture to a stream that keeps nothing, so the mapped
pictures are drawn all night on any computer; give the two displays monitors in *Settings ▸
Displays* to watch them. Tried only in simulation.


The show plays itself: every cue hands over to the next, and the last starts the first
again, so it laps for as long as you leave it. Each lap starts and stops H.264 (MPEG-4 where FFmpeg has no x264) and Hap
video, loops with keyframed speed, position, blur and rotation, a fade cue that moves a
picture, music through an echo, a live clock, a three-picture slide show, an OSC send
and a wait. About two hundred laps in eight hours is a couple of thousand FFmpeg
processes started and stopped.

To run any show unattended with the same log, set `NEWQ_STATS=1` (and `NEWQ_AUTOSTART=5` to press GO) in the environment before starting NewQ; `--soak` does this for you.

Before leaving: switch off sleep and the screen saver, set the displays and audio
device in *Settings*, and watch the first lap. In the morning close NewQ and read the
report (or make it again from the log with `newq --stats-report FILE.csv`, which also saves `FILE.report.txt` beside the log, the only place the report shows on Windows). It shows how memory, open files and threads moved (with the trend per hour, after the
first tenth of the run), the most FFmpeg processes at once, the worst late-frame share
and audio load, the longest stall of the main loop, and a list of anything that looks
wrong (memory growing, a stall over a second, a gap in the samples that means the
program froze, slept or was restarted). `newq.log` and `newq-crash.log` in the log
folder say what happened if it did stop. The CSV has a row every ten seconds, so a
night is about 3,000 rows.

## Keyboard

*Help ▸ Keyboard shortcuts…* shows this table in a window.

| Key                   | Action                                          |
|-----------------------|-------------------------------------------------|
| Space                 | GO on a cue list; on a timeline you are working on (a timeline list's tab, or the tracks editor you last clicked in or are pointing at): play / pause it — running, it pauses; paused, parked, at a pause cue or in a loop it does what GO does there; stopped, it runs |
| 0 (top row or keypad) | GO, everywhere (on a timeline, as GO does there: nothing while it runs) |
| Ctrl+Shift+A          | Audition the selected cue: heard and seen on this computer alone, never in the house |
| Esc                   | Fade out everything (press twice: stop now)     |
| P                     | Pause / resume everything                       |
| A                     | Arm / disarm the selected cue                   |
| any cue's hotkey      | Fire that cue (letters, digits and F1–F12; a cue given 0 takes it from GO) |
| ↑ / ↓                 | Move selection and playhead                     |
| → / Page Down         | Show mode: GO (the next slide of a slide show that advances on GO) |
| ← / Page Up           | Show mode: the slide before in such a slide show; otherwise pause everything, and again to fade it out |
| Ctrl+↑ / Ctrl+↓       | Reorder the selected cue                        |
| ← ↑ → ↓ / Shift+arrow | Move the selected corner 1 px / 5 px (while editing) |
| ← ↑ → ↓ / Shift / Alt (line-up) | Move the picked line-up point 1 / 10 / 0.1 pixel (once it is clicked in the projector's picture) |
| ← ↑ → ↓ / Shift+arrow (preview) | Move the selected pictures 1 / 10 display pixels (after a click in a preview; not in Show mode) |
| Wheel / F (preview) | Zoom the preview about the pointer / fit the display again |
| Ctrl+D / Del          | Duplicate / delete cue (all selected)           |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste cues                    |
| Ctrl+Alt+C / Ctrl+Alt+V | Copy the selected cue's properties / paste some of them onto the selected cues (a dialog asks which) |
| Ctrl+1 … Ctrl+6 (inspector) | Show the inspector's first … sixth tab (Basics, Triggers, Time & loops…), after a click in it |
| Ctrl-click / Shift-click | Add to the selection / select a run of cues  |
| Ctrl+Z / Ctrl+Y       | Undo / redo (Ctrl+Shift+Z also redoes)          |
| Ctrl+N / Ctrl+O / Ctrl+S | New / open / save show                       |
| Double-click a timeline group | Open it in the tracks editor            |
| Ctrl+wheel (tracks editor) | Zoom around the pointer                    |
| Alt while dragging (tracks editor) | Place freely, without snapping     |
| Ctrl+K (tracks editor) | Split the picked clips (or those under the playhead) at the playhead |
| Del / Shift+Del (tracks editor) | Delete the picked clips / ripple delete (close the gap) |
| Ctrl+C / Ctrl+X / Ctrl+V (tracks editor) | Copy / cut the picked clips / paste at the playhead on their tracks |
| Ctrl+D (tracks editor) | Duplicate the picked clips just after them     |
| Ctrl+Shift+S          | Save as                                         |
| Ctrl+Q                | Quit (asks first while cues play, in Show mode, or with unsaved changes) |
| Ctrl+F                | Find cues                                       |
| Ctrl+Shift+F          | Flag the selected cue (all selected) to come back to, or take the flag off |
| Ctrl+G                | Select the next flagged cue in the list and put the playhead on it (round from the top) |
| Ctrl+,                | Open / close the settings                       |
| Ctrl+Shift+L          | Show mode / edit mode (leaving show mode asks first) |
| Ctrl+Shift+O          | Show / hide the Overrides: master faders for each audio output's and display's level, on top of every cue |
| F (pointing at a 3D view) | See all of the 3D stage (double-click does too) |
| Esc (in a 3D view looking through a projector) | Leave the look through its lens |

Space, 0, Esc, Ctrl+Shift+A and the cues' hotkeys also work, the same way, while an output
window has focus (a cue given 0 takes it from GO there too); in show mode, so do the arrows
and Page Up/Down.

## Getting FFmpeg

NewQ runs `ffmpeg` and `ffprobe` as subprocesses, so you don't need FFmpeg
development libraries to build it. It looks for the executables in this order:

Release downloads already include FFmpeg; this section is for building from
source or swapping in a different FFmpeg.

1. the directory in `NEWQ_FFMPEG_DIR`
2. next to the NewQ executable, or in an `ffmpeg/` or `ffmpeg/bin/` folder beside it
3. `third_party/ffmpeg/bin/` in the project (for development)
4. your `PATH` (and Homebrew's prefixes on macOS)

Where to get it:

- **Windows:** download a build from <https://www.gyan.dev/ffmpeg/builds/> or
  <https://github.com/BtbN/FFmpeg-Builds/releases> and put `ffmpeg.exe` and
  `ffprobe.exe` in `third_party/ffmpeg/bin/` (or beside `newq.exe`).
- **macOS:** `brew install ffmpeg`
- **Linux:** `sudo apt install ffmpeg` (or your distribution's equivalent)

## Building

You need a stable Rust toolchain (<https://rustup.rs>).

```sh
cargo run --release                      # start with an empty show
cargo run --release -- path/to/show.newq # open a show
```

Platform notes:

- **Windows:** either the MSVC toolchain (needs the Visual Studio C++ build
  tools) or the GNU toolchain with MinGW works. This repository pins nothing, so
  run `rustup override set stable-x86_64-pc-windows-gnu` if you only have MinGW.
- **Linux:** install the ALSA headers first: `sudo apt install libasound2-dev`.
- **macOS:** no extra dependencies.

### Demo show and tests

```sh
scripts/make_test_media.sh third_party/ffmpeg/bin/ffmpeg   # creates test_media/*.mp4|png|wav
cargo run --release -- test_media/demo.newq
cargo test
```

The integration tests in `src/media/mod.rs` decode the test media with real
FFmpeg. They skip themselves if FFmpeg or the media are missing.

### Making a release

Bump `version` in `Cargo.toml`, merge to `main`, and wait for CI to pass there.
Then either push a version tag and the `Release` workflow builds and publishes
everything:

```sh
git tag v0.2.1 && git push origin v0.2.1
```

or, without pushing anything, comment `/release v0.2.1` on any issue or pull
request as the repository owner. The `Cut release` workflow checks that the tag
matches `Cargo.toml`, is new, and that CI passed on the tip of `main`, then tags
it and starts the `Release` workflow. Add `dry-run` (`/release v0.2.1 dry-run`)
to run the checks without tagging. The workflow can also be run from the
Actions tab (or `gh workflow run cut-release.yml -f tag=v0.2.1`). A tag with a suffix, like `v0.2.1-rc1`, is
published as a pre-release.

`scripts/package_release.sh` does the packaging and can be run locally after a
release build.

### Environment variables

| Variable          | Effect                                                              |
|-------------------|---------------------------------------------------------------------|
| `NEWQ_FFMPEG_DIR` | Folder containing `ffmpeg` and `ffprobe`                            |
| `NEWQ_MUTE`       | Output silence (the audio clock still runs); useful for testing     |
| `NEWQ_REQUIRE_MEDIA` | Make integration tests fail (not skip) without FFmpeg/test media |
| `WGPU_BACKEND`    | Force a graphics API: `dx12`, `vulkan`, `metal`, `gl`               |
| `WGPU_POWER_PREF` | `low` prefers the integrated GPU, `high` the discrete GPU           |
| `NEWQ_TRACE_OUTPUT` | Log the layer opacities of every frame each output composites     |
| `NEWQ_TEST_PANIC` | For trying the above: `engine@10` makes that part fail once, 10 s after starting (`engine`, `ui`, `outputs`, `render`, `audio`, `uploads`: the thread that writes pictures to the graphics card) |
| `NEWQ_LOG`        | How much the log says for this run, whatever the setting: `error`, `warn`, `info`, `debug` or `trace`, and parts by name (`NEWQ_LOG=debug,wgpu=info`). `RUST_LOG` is read if this isn't set |
| `NEWQ_STATS`      | Write a CSV of memory, CPU, FFmpeg processes, late frames, audio load and main-loop stalls (a file, or `1` for `newq-stats.csv` in the log folder) |
| `NEWQ_STATS_SECS` | Seconds between rows of that file (default 10)                      |
| `NEWQ_AUTOSTART`  | Press GO this many seconds after starting (`1` = 5), once, for shows that run unattended |
| `NEWQ_NODE_DIR`   | Folder of this computer's show network identity (`node.json`; default the log folder), to run several NewQs on one computer |
| `NEWQ_NET_PORT`   | First port of the show network's range (default 47820)              |
| `NEWQ_MEDIA_RATE` | Bytes a second the primary sends media at most (for trying transfers; default as fast as it goes) |

## How it works

```
 main thread ──── winit events, egui UI, Engine::tick (≈250 Hz while playing)
   │                 │
   │                 ├─ ffmpeg (video) ─► rawvideo yuv420p ─► VideoPlayer (frame queue)
   │                 ├─ ffmpeg (audio) ─► f32le stereo ─► ring buffer ─► cpal mixer
   │                 └─ uploads new frames to GPU textures
   │
   ├─ control render thread ── presents the egui UI
   └─ one render thread per output ── composites layers (YUV→RGB, opacity, fit)
```

- `src/show.rs`: the show data model and `.newq` (de)serialisation.
- `src/engine.rs`: GO, pre-waits, continue modes, transitions (crossfade/cut
  entry actions and dip mattes), fades (`Param` ramps), stops, preloading and
  A/V sync.
- `src/media/`: FFmpeg discovery and probing (`ffmpeg.rs`), video decoding
  (`video.rs`), audio decoding and mixing (`audio.rs`).
- `src/gpu.rs`: the wgpu compositor and YUV→RGB shader.
- `src/render.rs`: per-window render threads. Presenting can block on vsync,
  or for much longer when the OS throttles a covered window, so the main thread
  never presents. It posts the latest frame into a latest-wins mailbox instead.
- `src/app.rs`: windows, monitors and wiring. `src/ui.rs`: the control UI.

Fades and crossfades are done by NewQ, not FFmpeg filters, so they are
live: a fade cue can start at any moment, and opacity blending happens in gamma
space like a hardware video mixer.

## Known limitations / roadmap

- Video with an alpha channel plays (ProRes 4444, Hap Alpha, NotchLC, QuickTime
  Animation: see *Video with transparency* above), but a WebM's VP8/VP9 alpha
  doesn't: FFmpeg's own VP9 decoder leaves it out, so such a clip plays opaque.
- A timeline that follows timecode slower than real time (a tape running
  slow) lets the sound of its clips run ahead of the picture: sound is only
  skipped forward, not slowed. Only a timeline group can be set to follow
  timecode from the inspector (a timeline list has no place for it yet).
- Very large files (4K60) push a lot of raw video through a pipe; NewQ
  decodes at the output window's resolution to keep this down.
- Fullscreen output on a second display has had little testing on Windows
  (starting with more than one display has crashed for at least one user: see
  the crash log section above), and on a Mac the main window has gone missing
  with two displays; macOS and Linux builds are covered by CI but haven't been
  run by hand.

## Trademarks

QLab is a trademark of Figure 53, LLC. NewQ is an independent project, written
from scratch and not affiliated with or endorsed by Figure 53; it mentions QLab
only to say which control messages it understands. NewQ contains no QLab code, files or
text.

## License

NewQ is licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT),
at your option. FFmpeg is a separate program under its own licence (LGPL/GPL
depending on the build); if you distribute FFmpeg binaries alongside NewQ,
follow FFmpeg's licence terms for them.
