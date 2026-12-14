# The compositor and displays

Covers `src/gpu.rs`, `src/render.rs`, `src/upload.rs`, `src/adapters.rs`, `src/mesh.rs`, `src/blend.rs`, `src/pattern.rs`, `src/color.rs`, `src/monitor.rs`, `src/mpcdi.rs`, `src/mpcdi_live.rs`, display routing in `src/app.rs`.

Moved word for word from the Layout section of `CLAUDE.md` (commit 2589061). Read this before
working in these files, and keep it true when the code changes. A heading that says "Part of"
is a piece of a longer entry that covered several areas.

See also: `network.md`'s "after the 0.24.4 review" block has `upload::first`, the uploads thread's
restart and `adapters::look_every`.

- `src/gpu.rs`, `src/render.rs`: the compositor and the per-window render threads.
  Every `queue.submit` goes through `Gpu::submit` and every `surface.configure` through `Gpu::configure`
  (`Gpu::gate`, a RwLock): configuring waits for the device to go idle and fails if another thread submits
  meanwhile; a Mac whose external display went off left the control window undrawn for 34 s.
  `src/upload.rs`: texture uploads are off the main thread. `Uploader` (an "uploads" thread) takes each
  frame from `update_outputs` (a copy into a recycled buffer, or the engine's `Arc<RgbaImage>` for
  stills, clocks and cards), latest wins per texture (`Pending`), writes it, submits (`Gpu::flush_uploads`:
  wgpu holds each staging copy until a submit, and a Mac stops presenting a background window, so nothing
  else submits; this was 81 GB in a Medium test run in the background) and polls the device for a loss
  every `POLL_EVERY`. A layer is drawn only once `LayerTexture::is_filled`; `App::uploads_waiting` redraws
  when it arrives. Two Mac tests had the main loop wait 100-180 ms in `write_texture` with 1-5 ms of CPU;
  headless, another thread's submit made a 1080p upload wait up to 2 s. `NEWQ_UPLOADS_ON_MAIN=1` keeps the
  old path. Textures are still made on the main thread. Tried headless only.
  `src/adapters.rs` (pure): which adapter (`better`: wgpu's pick stands unless software; else discrete,
  integrated, virtual, other; software (`Kind::of`: Cpu or Basic Render Driver, llvmpipe…) only alone),
  `SOFTWARE_GRACE` (3 s after a loss), `look_every`, `switch_back`/`failed_switch`/`after_failed_switches`
  (30 s, 2 min, 8 min, give up), `SoftwareDrawing` (`StatusReport.software_drawing`, serde default),
  `status`. Windows' basic display driver per screen (no driver for its chip, Code 31):
  `monitor::windows_adapter` (`EnumDisplayDevicesW` on the output's `\\.\DISPLAYn`: `DeviceString`, and the
  untranslated `Service` of `video_service_key(DeviceKey)`) -> `adapters::is_basic_display_driver` (pure)
  -> `Identity`/`MonitorInfo::basic_driver` -> `MonitorReport.basic_driver` and `MonitorRate.basic_driver`
  (serde default, unwritten when false); words `basic_driver_sentence`/`_report`, said by
  `ui/network::slow_drawing`, `net_judge::drawing_findings` (a Problem), `basic_driver_status` (status
  bar), `monitor_label` and an `Engine::problem` when the monitors change. The Windows call never ran here.
  `Gpu::new(instance, window, allow_software)`; every rebuild uses a fresh `gpu::instance_for`
  (an old DXGI factory never sees the card back). `app.rs`: `SoftwareWatch` looks on a `gpu-look` thread
  (`gpu::hardware_offered`) and sets `to_hardware`, which `watch_gpu` rebuilds by the loss path.
  `gpu::drawing_in_software()` feeds `LocalFacts.software`, `slow_drawing` and Test Mode. `render.rs::Ready`:
  a surface that won't configure skips frames (`Gpu::try_configure`, retried every 250 ms;
  `get_current_texture` in `catch_expected`). A 0.24.3 laptop lost its NVIDIA driver to a Windows driver
  update mid-test and stayed on Basic Render Driver. Tried under Xvfb with a fake look answer only.

## Part of the `src/remote.rs` entry (a run of other files' notes): display slots

  Displays: the show has `DisplaySlot`s (Display 1, 2…) each assigned to a
  monitor by the user; `show.rs::slot_state` finds the monitor and never picks
  another, `app.rs::route_outputs` places outputs, and `Show::assign_displays`
  gives older shows (Auto/Display placements) their displays once.

## Part of the `src/remote.rs` entry (a run of other files' notes): mesh warp, edge blend, part of a picture

  `src/mesh.rs`: the mesh warp (a Hermite spline through a grid of points);
  the vertex shader in `gpu.rs` does the same sums, cutting each layer into
  a 48x48 grid of cells, and a test renders it and compares.
  0.30: up to 33 × 33 (`mesh::MAX_LINES`; 0.29's `is_valid` refuses more, so an older NewQ
  draws such a mesh as none). `LayerUniform` keeps `mx`/`my`/`mesh` last (`LINE_VECS` 9,
  `MESH_VECS` 545, about 9.4 KB, under the 16 KB downlevel limit) and `LayerUniform::used`
  writes only the head without a mesh, or up to its last point with one. `mesh_cells`: 48
  cells per side up to 9 lines (as before), then 4 per interval (128 at 33). UI: `mesh_handles`
  takes the mouse in one `interact` and picks the nearest point within `handle_reach` (half
  the least neighbour gap, 3-10 points), dots drawn smaller where they crowd. Tests:
  gpu.rs `a_33_by_33_mesh_…`, `the_shaders_room_for_a_mesh_…`, mesh.rs 33 resampling and the
  0.29 mesh JSON byte for byte, `ui/projection_tests.rs` (click, arrow key, drag on a 33 × 33
  grid, both interfaces; in the new interface the edit ends when the settings close, so the
  test sets it again on the Operator view).
  `src/blend.rs`: the edge blend maths (test-only reference for the blend
  shader in `gpu.rs`). The black-level lift (0.30, gaps plan "Projection
  rules"): `EdgeBlend::black` (the projector's black as a share of its white;
  serde default, unwritten at 0; `OutputConfig::blend` is now skipped by
  `EdgeBlend::is_unset`, so a level kept with no fades is not lost; `clamped`
  keeps it in 0..`MOST_BLACK`). `blend::lift` (the light added: 0 inside any
  fade, else `l = b/(1-b)`), `lifted` and `drawn` are the reference: in
  light, `s' = (l + (1-l) s^gamma)^(1/gamma)`, so the lifted light is
  `2b + (1-2b)s^g` against the overlap's `2b + (1-b)s^g` (within `b s^g`;
  the first 0.30 lift, `k + (1-k)s` by a blend state, matched only at black:
  review). While `EdgeBlend::lifts` (a level and a fade), `Gpu::composite`
  draws the layers and the fade into `BlendPass`'s own texture
  (`LiftScratch`, the target's size from `target.texture().size()`, kept,
  made again at a new size) and a second render pass in the same encoder
  draws `LIFT_SHADER` (its own module: `BLEND_SHADER` is unchanged;
  `textureLoad` of the picture, the texel as it is inside a fade, lifted
  outside) to the target; off records exactly the 0.29 commands and uniform
  bytes and makes nothing. A 2 × 2 grid's four-black corner isn't matched.
  UI: `black_level_row` in `edge_blend_editor`. Tests: `blend.rs` (two
  projectors' floor flat in a CPU light model with a black term; lifted
  light against the overlap's at signals 0, 0.05, 0.2, 0.5, 1 within
  `b s^g + 1e-5`), gpu.rs `the_black_level_lift_…` (lavapipe: bands byte for
  byte as off, the rest within 2 steps of `drawn`, off's ways all equal; a
  mid grey 128 at 3% black drawn 134 within 1 step), naga HLSL/MSL of the
  fade, lift and compositor, `ui/projection_tests.rs` (by mouse).
  A display can show a part of another's picture
  (`OutputConfig::part_of`): `app.rs::update_outputs` draws the other
  display's layers through that part; windows drawing the same layers need
  different `Slot::Window`s or their uniforms overwrite each other.

## Part of the `src/remote.rs` entry (a run of other files' notes): test patterns

  `src/pattern.rs`: the fourteen test patterns (`show::PatternKind`), drawn on the CPU by
  `render_shaped` (`render` is the tests'), given the shape of the output's canvas: the default
  `SmpteHd` (`smpte_hd`, ARIB STD-B28 / SMPTE RP 219 from the standard's figure and Table A-5:
  rows 7/12, 1/12, 1/12, 3/12; the coloured ends stay 16:9's width on wider displays; tested pixel
  by pixel at 1920x1080) and the classic `Smpte` (0.24.6's default) keep their bars 4:3 and fills the rest with grey side panels (none at 4:3 or narrower;
  0.24.6's port had 16:9/16:10 variants, dropped before release); `app.rs` caches one per display by
  kind, number, drawn size and canvas. `PatternKind::draws_number` greys the Number checkbox. The SMPTE bars are full-range RGB: black is 0 everywhere,
  PLUGE above black `ABOVE_BLACK` (10), below black can't exist so it is 0. `PatternKind`
  deserialises leniently (an unknown name is the default), shows too. `OutputConfig::pattern_number`
  (the Number checkbox, on unless written `false`): `app.rs` passes number 0, which `pattern::render`
  draws as no number.

## Part of the `src/remote.rs` entry (a run of other files' notes): device loss, colour, monitor names

  `src/gpu.rs` also notices a lost graphics device (`DeviceLost`) and
  `app.rs::watch_gpu` rebuilds every window's device, surface and render thread;
  `NEWQ_LOSE_GPU_AFTER=<seconds>` destroys the device on purpose to test it.
  `src/color.rs`: colour adjustment and chroma key maths; the shader in
  `gpu.rs` does the same per pixel (a test renders it on a real GPU if there
  is one; `NEWQ_REQUIRE_GPU=1` makes having none a failure).
  `src/monitor.rs`: what a display is called (a Mac's name for it) and where a
  window starting on it goes. winit's Mac `name()` is "Monitor #" and a number,
  and its `position()` is in that display's own pixels, so convert to points.

## Mapped projectors' pictures (mapping plan round 1, `.claude/notes/mapping-plan.md` 4.1, 4.5)

  `src/mapped.rs` (`mapped_tests.rs` beside it): a mapped projector's display shows, per pixel,
  its feed's canvas at the place a `LensMap` gives (byte layout in the module header, packing
  functions `pack_place`/`pack_how`/`pack_depth` and `WGSL_UNPACK`; `CpuMap` and
  `LensMap::from_cpu` for made-up maps; `LensMap::stamp` is unique per map). `Drawer` (one per
  thread that draws: made at the first mapped frame by `draw_mapped`, in error scopes, so a window
  with no mapped display never makes one) draws each `MappedFrame`'s canvases with the compositor
  through `Slot::Map(owner, frame * 4 + feed)` (`MapOwner::number`: windows 0-7, captures 8-15,
  throws 16-31; indices past every `Slot::View`), then the map pass (`MAP_SHADER`, one triangle,
  `textureLoad` of the map, `textureSampleLevel` of the feed, times coverage and, with `shares`,
  `share^(1/gamma)`) into `frame.target`, marked filled once (its stamp then stays). Canvases,
  uniforms, bind groups (by map `Arc` and canvas serial) and the target's view are kept between
  frames. `render.rs`: `OutputJob::Frame::mapped` (`OutputThread::submit_mapped`) and
  `CaptureJob::Picture { groups, mapped }` (`CaptureThread::submit_mapped`); both loops call
  `draw_mapped` before their own composite and submit it all together (with none, `output_loop`
  submits `[cmd]` as before). `Shot::mapped` (map stamp, shares, canvases' layer shots, moving
  screens) tells a mapped window's new pictures. `app.rs`: `lens_maps` asks
  `StageLive::lens_map` every pass for each `mapped::wanted` (the window at its area's size, a
  stream at the stream's size) and keeps `mapped_targets` (made again only at a new size, cleared
  with a lost device); a mapped display's `OutputSetup` ignores its corners, mesh, part and picture
  size and takes `Projector::fine` as its mesh; its one layer is its target (`whole_layer`), none
  till its map lands (black); it is not in `pictures`. `mapped_frames` builds the frames after the
  loop from `stage_live::feed_groups` in the map's feed order. The screen's submit carries the
  frames of the displays on it (`maps_sent`: a new map, or a canvas's groups moved, redraws
  though nothing plays); `make_map_slots` makes the `Slot::Map`s on the main thread
  (`LayerTexture::ensure_slot`) so the output thread makes none. `lens_maps`, `canvases_of`,
  `mapped_frames`, `may_stream` are free functions, tested in `app::tests`. `is_preview_work`/`uploads_now`:
  a canvas a map here uses (`map_feeds`, and `StageLive::feeds_output`) is never preview work.
  `update_streams`/`may_stream`: a mapped display is streamed though it keeps `part_of`, at
  `stream_picture` (the projector's own pixels), as its target stretched, `shares` off. Tests:
  made-up maps pixel for pixel, the fine-tune mesh, two windows on one canvas, slots apart from
  views, naga HLSL/MSL, an unmapped display unchanged byte for byte, the new-picture count, the
  stream through FFmpeg, the preview rule (pure). Tried on lavapipe only; never a real projector,
  card or the app with a baked map.
  Round 3 (agent B), **the live pass** (`mapped_live.rs`, `mapped_live_tests.rs`; plan 4.2): a
  screen `Show::movable` names is never in a map; every piece of one (moved or at home) is a
  `MovingScreen` in the frame, drawn in the map pass's own render pass after its triangle: corners
  through `MappedFrame::lens` times `matrix`, uv through the piece's `region` into its feed's
  canvas, hidden where `LensMap::depth` is nearer than the fragment's distance from the lens
  (`live::eye_of(lens)`) by more than `lensmap::SCREEN_SLACK` (depth 1.0, all 255, is nothing; a
  map without depth hides nothing), faded over the last pixel by uv (one-piece screens only: a
  faceted screen's pieces don't fade, or their joins would show), black and in the way when turned
  away (`front_only`) or showing no canvas of the frame (unfed, LED, a fifth). No depth buffer: the
  main thread sorts the pieces far to near (`live::moving_for`, by each piece's box middle from
  the lens). `LiveKit` (pipeline) is made only at the first frame with a moving screen, in its own
  error scope; `FrameLive` keeps a frame uniform, one pieces buffer of `MAX_PIECES` (256) slots
  with dynamic offsets (stride from `min_uniform_buffer_offset_alignment`) and a reused staging
  `Vec`; meshes are uploaded once by `mesh_key` (`Drawer::meshes`, dropped only when a new one is
  made and they weren't drawn lately). A frame with none draws exactly as before (byte for byte,
  also on a drawer that drew some). `app.rs`: `MappedTargets` carries the shape each map was made
  at (`p.aspect(size)`, or `shape_of` for a throw) and `mapped_frames` sets `lens` from
  `lensmap::lens_matrix(p, aspect)`; `MovablePieces` (`live::movable_pieces` from
  `UiState::stage.scene`, made again only with the scene's key or the movable set) and one
  `Engine::moved_screens` snapshot a pass, used by every frame (window, stream, throw) and by
  `StageLive::send`; `maps_sent` and `Shot` keep moving screens as plain values
  (`mapped::moving_shots`, no mesh compared) and `Shot` the lens. Tests: moved flat, curved and
  faceted screens, a box in the way, in front of and behind a still screen, turned away and rear,
  two projectors from one tick, 16 moving screens and a still one, none (byte for byte), a stream's
  owner, naga HLSL/MSL; each against `lensmap::reference` with the screen standing there, through
  the map pass, within 3 steps away from edges, with made-up depth pictures (`pick`'s distance).
  Tried on lavapipe only.
  0.29 (agent A): `MovingScreen::from` (`CanvasFrom`) replaced `region`; the live pass's piece
  uniform carries `mode` and `throw_m`, so a screen of a canvas laid out from a seat is thrown
  from where it is this frame (`stage3d.md`, "Laid out from a seat"); `MovingShot` keeps `from`.

## MPCDI files (0.30, gaps plan "Projection rules")

  `src/mpcdi.rs` (pure; `mpcdi_tests.rs` has the test writer `write_file`/`TestRegion`, no
  downloaded samples): reads a `.mpcdi` zip (`mpcdi.xml` via roxmltree, case-insensitive names;
  per region a PFM warp, alpha PNG with `gammaEmbedded`, beta PNG), every size checked before
  anything is made, every failure a sentence. Memory (review): a map over `MAX_PIXELS` (10
  million) refused from its header; the PFM read from the zip straight into `[f32; 2]` places
  (`read_pfm`, no more than the header says, `\r\n` header ends), a PNG part up to `MAX_PNG`
  (64 MB) let go once decoded (first channel at any depth); a file's maps kept within `MAX_KEPT`
  (256 MB, `Room`, `read_regions_within`); at most `MAX_REGIONS` (256) regions; `region_list`
  names 8, each cut to 40 characters; a part's name matched in any case when not exact. What was
  assumed (the spec wasn't read) is in its header: PFM rows bottom-up, warp samples corner to
  corner, a 2D value a place in the buffer (0,0 top-left, y down), alpha without `gammaEmbedded`
  linear, `in·α·(1−β)+β` with both maps in the alpha map's gamma (beta turned like alpha,
  `β^(g_a/g)`: unconfirmed against a real VIOSO/Scalable file), the 3D profiles through the
  region's frustum and `coordinateFrame` (never checked against a real file). `bake` makes a
  `mapped::CpuMap` at the window's size: place in `place`, `how = [255, feed 1, alpha^(g_a/g),
  255 - beta^(g_a/g)]` (g the display's `blend.gamma`), nothing (and only the floor) outside the content.
  The map pass (`mapped.rs::MAP_SHADER`) has `MappedFrame::beta`: with it, `rgb = b + (1-b) rgb`,
  `b = 1 - how.a` (false for every lens map; naga HLSL/MSL test covers it).
  `src/mpcdi_live.rs`: `MpcdiLive` (in `App`): every display naming a file has it read on an
  "mpcdi-read" thread through `stage_live::locate` (R20), kept by `Stood` (located path, length,
  mtime), read again when two looks (`watch_every`, an "mpcdi-watch" thread) agree on a change, at
  once when it comes or goes (a new copy arriving on a follower, the file missing or read badly
  keep the last whole read and its bakes, `Kept`, said on the row in red, read again when it
  changes; only removing it or switching it off gives the display's own warp back; a panic is a
  failure of the file as it stood; a thread that wouldn't start or stopped before `stood` was
  known is retried from 2 s doubling to a minute, `retry_at`, on `look_after_at`'s clock, and
  `spawn` is a test's stand-in; each file's lines said once, `FileEntry::say`; no file named is
  `Status::NoFile`); `Status` per display (`words`, said on the row) and regions per file
  for the UI (`UiState::mpcdi`); `Want`s (`app::mpcdi_wants`: an enabled display here with a
  monitor and a window, `Show::mpcdi_of` = on, a file and region, not a sub display, not a mapped
  projector's) bake on "mpcdi-bake" threads keyed by read, region, size, gamma, content and feed,
  the last bake kept till the next lands; `maps` uploads once (`LensMap::from_cpu`, a write, no
  submit), `forget_gpu` on device loss. Threads use `crash::OnPanic` (+ `catch_unwind` for the
  read); a panic is a failure of the file, never a loop. `app.rs`: `mpcdi_targets` (render
  targets, by display), `OutputSetup::mpcdi`; a display whose map is ready keeps its own layers as
  its picture in `pictures` (the feed: its own, or with `part_of` the whole picture, read as
  `Content::Buffer`), and its group becomes the target (`whole_layer`, its own canvas, pin
  identity, no mesh or slice: `display_group`, pure, which with no target is the 0.29 sums);
  `mpcdi_frames` (lens identity, no moving screens, `shares` off,
  `beta`; the feed is `mpcdi_feed`: what the display drew unwarped, the layers `display_group`
  handed back, kept in `mpcdi_own` with their canvas, and its own sub displays in their areas of
  its part, so ready and not ready show the same up to the warp, whatever its source's state)
  join the mapped frames, so the window thread draws them as mapped pictures
  (`maps_sent` sees a new map). Its edge blend isn't drawn (the screen's `blend`), its sub
  displays aren't drawn again (they are in its feed; `screen_list`, `screen_blend`, pure), its stream sends its picture before the
  warp (`mpcdi_content`), a 3D view's throw of it has no blend; its feeds are output work
  (`map_feeds`). Not ready (reading, arriving, missing, broken, off): `setup.mpcdi` is None and the
  display is drawn by the unchanged code, with its own corner pin, mesh and blend: the follower's
  rule chosen here. Tests: `mpcdi_tests.rs` (reader, every error's words, bake), `mpcdi_live_tests.rs`
  (follower arriving late, broken/missing/no region on the row, changed on disk and put back, a
  new size, off), `mpcdi_app_tests.rs` (a module of `app`) on lavapipe (a known warp within 1 step, blend and
  black level within 2, off wants and makes nothing, a part's feed is the whole picture; and
  `off_or_not_ready_draws_…`: through `display_group`/`screen_list`/`screen_blend` and the blend
  pass, no file, arriving and off after ready are byte for byte the display's own pin, mesh and
  blend, ready is the file's flip within 1 step),
  `net/store/tests.rs` (travels, read from the store's copy), `show.rs` (compat), `ui.rs`
  `a_missing_mpcdi_file_is_in_the_media_window_…`. A part display's own test pattern, frame rate and sub displays are in
  its feed (`a_part_displays_picture_is_the_same_whether_its_map_is_ready_or_not`, lavapipe,
  within 2 steps away from the sub's edges, the source switched off). Not done: `update_outputs` itself isn't driven by a test (it
  needs windows; its pieces are the pure functions above); the app was run headless only to see
  the row read the file (no output window); tried only in simulation.
## Shader cues' pictures (`src/shader.rs`)

  `ShaderRunner` (thread "shaders", started by `App::update_outputs` only once
  `Engine::plays_shaders`, dropped in `forget_pictures`): jobs merged newest-per-target; a program
  is checked by naga (`wgpu::naga`, no new dependency: `check`, the error in the file's line
  numbers) then made in Validation and Internal error scopes; `status(id)` keeps the result.
  Draws into the layer's `LayerTexture::new_target` (`is_target` added) with a uniform buffer per
  target, through `Gpu::submit`, then `mark_drawn` (stamp moves). `app.rs::picture_layers` takes
  `shaders` and draws only where `upload` is true and the runner says a refresh has passed (`due`, `interval`: a program slower than a refresh is asked for less often; each batch is waited for on the card, `wait_done`; a program drawing when the card is lost is `STOPPED_THE_CARD` for the run; a stopped thread is started again, `is_dead`) (so a preview-only display's shader goes at the
  governor's pace and `held_layers` keeps the last picture); a shader that failed is skipped
  without setting `uploads_waiting`. The compositor shader is unchanged. Tests:
  `src/shader_tests.rs` (lavapipe: drawn and composited, its time and parameters in the pixels;
  three broken shaders told in words, nothing drawn, the thread going on). A shader that loops
  for ever can't be stopped (the driver's reset does).

## Picture precision: 16-bit displays (`src/deep.rs`, `deep_tests.rs`)

  `OutputConfig::precision` (`show::Precision`: `Eight` default and unwritten, `Sixteen` (dithered
  to 8), `SixteenTo10` ("16-bit, to a 10-bit monitor": `Rgb10a2Unorm` where the surface offers it,
  `sends_ten_bits`; owner's ruling: a surface offers 10 bits whatever the link carries, DX12
  always, Metal whenever the card has the format, so 10 bits is never taken by itself), a newer
  NewQ's kept in `Other(Kept)` and drawn at 8; `show/precision_tests.rs`, including a reader that
  knew only 8/16 keeping `SixteenTo10`). `Show::precision_of` (a sub display's is its display's);
  `Show::decodes_deep(id)` (pure): the display (or a sub display's display) has a monitor and is
  16-bit, or a display with a monitor showing part of it is, or (0.38) a screen of the 3D stage
  shows its picture while a 16-bit display with a monitor shows the stage (its feed is then 16-bit,
  `stage3d.md`). Otherwise a monitor-less display (a canvas, a preview) is never, whatever its
  setting. `app.rs`
  fills `Engine::deep_outputs` from it only when `Gpu::reads_deep`. Show-wide was considered and not taken: the setting
  belongs where the edge blend is (a projector's), and a show with one LED wall and blended
  projectors pays only for the projectors.
  **The window** (`render.rs::output_loop`): `deep::WindowKit` replaces the compositor pipeline
  and `BlendPass` the loop made; `OutputJob::Frame::precision` (from `app.rs::screen_precision`,
  the screen's display's; `ScreenWindow::precision` is a redraw like `blend`; `Shot::precision`).
  At 8 bits `WindowKit::draw` records exactly the 0.33 commands (one composite straight into the
  surface: `at_8_bits_a_window_draws_exactly_what_it_drew_before`, byte for byte against the raw
  calls, the scene with RGBA and YUV layers) and drops its `DeepKit` (66 MB at 4K). At 16 bits a `DeepKit`
  (made at the first 16-bit frame, again for a new surface format) composites into its own
  `Rgba16Float` picture (`deep::DEEP`, kept, made again at a new size) with a 16-bit compositor
  pipeline and `BlendPass` (fades, lift, mesh, pin: the same shaders), then `PRESENT_SHADER`
  draws it on the surface: `floor(v * L + t) / L` with `L` the surface's levels
  (`dither_levels`: 255, 1023 for `Rgb10a2Unorm`, 0 = none for float or sRGB surfaces: an
  sRGB-only surface isn't dithered, documented) and `t` an 8 × 8 Bayer threshold squeezed into
  [`dead`, 1 - `dead`] (`dither_dead`: `DEAD` = 0.13 at 8 bits, just over f16's worst error on
  an 8-bit code, a whole step near white, 0.1245, as lavapipe rounds toward zero (Vulkan allows
  it; nearest would need 0.0623, and 0.07 failed on lavapipe); 0 at 10 bits): static (no shimmer on projectors, a still picture's frames
  identical), exact black and white, every 8-bit code through f16 unchanged. Not mean-exact: a
  tile's mean is within `dead` + 1/128 of a level. `surface_format(base, offered, precision)`
  (pure): `Rgb10a2Unorm` only for `SixteenTo10` and while offered. `output_loop` asks
  `get_capabilities` once; a format change goes through `Ready::configure` and
  `deep::after_configure` (pure: a refused 10-bit format falls back to the first at once, is
  asked for again after `RETRY_CONFIGURE`, and after a second refusal leaves `offered` for the
  window's life; the first format's own failures stay `Ready`'s). Rgba16Float rather than
  Rgba16Unorm: core in WebGPU (renderable, blendable, filterable everywhere; premultiplied
  blending needs blendable), finest in the dark. Cost: 8 bytes a pixel and one more pass.
  **Deep layers** (`gpu.rs`): `features_for` asks the device for `TEXTURE_FORMAT_16BIT_NORM`
  beside BC where offered (`Gpu::reads_deep`; no global flag: `deep_outputs` is empty without it).
  `LayerTexture::wide` (16-bit uploads): `new_yuv_deep` (R16Unorm planes of yuv420p10le; `yuv_rows_10`: Y' = (code - 64)/876, C =
  (code - 512)/896 from a sample of code/65535), `new_rgba_deep` (Rgba16Unorm, rgba64le: ProRes 4444, and NotchLC whose 12 bits it keeps),
  `new_rgba_float` (Rgba16Float, uploaded half floats: an EXR's light, `is_float`; `wide`, so two
  bytes a sample; 0.38), `new_target_deep` (Rgba16Float, drawn into: `is_deep_target`, by
  `target_format`, not `wide`). An uploaded half-float texture (`is_float`; not a 16-bit target,
  which holds no light past white) draws in the compositor's **mode 3** (sampled as mode 0). Its colour matrix's and sharpen's clamps go to 65504 (`top`) instead of 1
  only when the uniform's `past_white` is set: `Gpu::composite_past_white(.., true)`, which only
  `WindowKit::draw` uses, for a 16-bit window whose present pass encodes PQ or HLG. Every other
  draw (`Gpu::composite`: SDR windows, previews, streams, mapped/MPCDI targets, stage feeds)
  clips a half-float layer at white in the layer pass, before opacity, the fade and the edge
  blend, so an EXR faded on an SDR display is what its 8-bit decode faded is (found in review:
  clipping only at the present pass made 4× white at half opacity near white, and a band in a
  blend overlap). Values ≤ 1 come out the same either way. So an EXR's highlights reach an HDR
  display only drawn straight onto it, not through a mapped/MPCDI picture or the 3D stage;
  `upload_yuv`/`upload_rgba` take two bytes a sample for a wide texture. `app.rs::video_texture`
  picks by `VideoPlayer::{rgba,deep,float}`; `picture_layers`' `fits` compares `is_wide` and
  `is_float` (stills: `image_texture`/`image_fits` by `ImageDepth`), and a deep
  player on a card without 16-bit textures (a device rebuilt on another adapter) is left out and
  said once (`WIDE_REFUSED`; a cue started again decodes at 8;
  `app::tests::a_10_bit_film_on_a_card_without_16_bit_textures_is_left_out`, with
  `Gpu::headless_without_deep`). An 8-bit display sharing a film with a 16-bit one samples its
  10-bit texture, rounded without dither (accepted, in the README). **Mapped/MPCDI**: `mapped::Drawer` keeps a
  second `Kit` and `LiveKit` for `DEEP` targets (`deep_kit`, `deep_live`, made at the first deep
  frame; `FrameKit::deep` starts a frame's canvases and bind group again when its precision
  changes); `app.rs::lens_maps` makes a `MapUse::Window` target deep for a 16-bit display (a
  stream's and a 3D view's light stay 8), `mpcdi_targets_at` the same. **3D stage**:
  `StageLive::output_layer_at(.., deep)` (deep when `decodes_deep(source)`), `stage_render` draws
  the view at its target's format (`Renderer` keeps pipelines per format); its feeds are 16-bit
  while a 16-bit display shows the stage (0.38), its throws stay 8-bit (`stage3d.md`). **Streams** composite their own Rgba8 picture from the layers (16-bit
  ones sampled down: `a_16_bit_displays_layers_stream_at_8_bits`). Previews stay 8-bit (the
  control window's format; the governor unchanged).
  Tests (lavapipe): `deep_tests.rs` (8-bit byte for byte; the edge blend's ramp at 16 within a
  10-bit step of `blend::drawn` with > 900 levels over 1024 px, 8-bit ≤ 256 and off by > 0.3
  level; the dither: Bayer a permutation, black/white/8-bit levels kept, a tile's mean within
  `DEAD`, the present pass pixel for pixel `dithered`, an 8 × 8 patch's mean moving within 4 px
  along a dark ramp where 8 bits holds 12+, the mean within half a level; 10-bit FFV1 films
  written as raw yuv420p10le by the test: a ramp > 600 levels across, each within 1.5 10-bit
  steps of its code, 8-bit decode ≤ 256; a dark ramp dithered on an 8-bit window; a saturated
  colour within 1.5 10-bit steps of its codes and 1.5 levels of the 8-bit decode (the chroma
  rows); ProRes 4444 as rgba64le; a 10-bit stream; naga HLSL/MSL of the present shader; and,
  `#[ignore]` (Xvfb: `xvfb-run -a cargo test deep:: -- --ignored`), a real `OutputThread`
  window presenting at 8, 16 and 8 bits, each a new picture), `mapped_tests.rs::a_16_bit_displays_mapped_picture_is_drawn_at_16_bits`,
  `stage_live_tests.rs::a_16_bit_display_that_shows_the_stage_is_drawn_at_16_bits`,
  `ui/projection_tests.rs::picture_precision_is_set_to_16_bit_and_back_by_mouse`. Lavapipe offers
  Rgba16Float/R16Unorm/Rgba16Unorm/Rgb10a2Unorm as render targets, blendable and filterable, but
  its Xvfb surface offers only Bgra8: the 10-bit surface path never ran. Lavapipe filters 8-bit
  textures in 8 bits (a stretched 8-bit texture is no ramp source there). No real 10-bit monitor,
  projector or card. HDR: below.
  After review (Dec 2026): `every_8_bit_code_survives_16_bits` (lavapipe, Rgba8 and Bgra8, all 256
  codes over a whole tile), `the_dead_zone_holds_every_8_bit_code_through_a_half_float` (CPU, worst
  0.1245 < `DEAD`, nearest and toward zero), `a_10_bit_surface_is_dithered_with_no_dead_zone` (an `Rgb10a2Unorm` texture as
  the surface: pixel for pixel `dithered(.., 1023, 0)`, mean within 1/128 + 0.01 of a 10-bit
  level), `a_refused_10_bit_surface_is_tried_once_more_then_given_up` (pure),
  `back_at_8_bits_a_window_lets_its_16_bit_picture_go`; the ignored window test also draws
  `SixteenTo10` (dithered: Xvfb offers no 10-bit surface) and fails after a minute without a
  picture.

## HDR output: PQ and HLG (`src/deep.rs`, `deep_hdr_tests.rs`)

  `OutputConfig::range` (`show::DynamicRange`: `Sdr` default and unwritten, `HdrPq`, `HdrHlg`, a
  newer NewQ's in `Other(Kept)` sent as SDR) and `OutputConfig::sdr_white` (nits, `SDR_WHITE` =
  203, BT.2408, unwritten at 203; read leniently, `sdr_white_lenient`: any number within
  `SDR_WHITE_RANGE` 80-1000 without a clamp, ±1e39 (an `f32` infinity, which JSON would write
  back as `null`) to the end it is beyond, NaN or no number 203). `Show::range_of` (pure): HDR
  only while `precision_of` is 16-bit, a sub display's its display's; `sdr_white_of` likewise.
  `show/range_tests.rs`.
  **The monitor's state.** A surface's offer is not the monitor's: wgpu 30's Direct3D 12 offers
  `Rgb10a2Unorm` + PQ unconditionally (Windows tone-maps PQ to an SDR monitor) and never HLG;
  Metal offers PQ and HLG on any macOS 11+. So `app.rs` reads `Surface::display_hdr_info` (the
  surface is shared, `Arc`, with `OutputThread::monitor_hdr`; Metal answers only on the main
  thread) every `HDR_READ_EVERY` (2 s) while the display asks for HDR, and sends
  `deep::MonitorHdr::of` it with the job (`deep::Hdr::monitor`): a Mac's headroom (`On` when the
  current or the potential EDR headroom is over 1: the current one stays 1.0 until a window on
  the screen asks for EDR, which a PQ window only does once configured, so it alone would never
  start; `Off` when read and not over 1), else Windows' `coarse.high_dynamic_range` (the
  output's colour space is PQ: *Use HDR* on), else `Unknown` (Vulkan on Linux, off screen).
  `Off` sends SDR whatever is offered; `Unknown` sends the pair and says it can't be confirmed.
  A change of it makes the window read its capabilities again (`Asking::restore`).
  **The window** (`render.rs::output_loop`): `app.rs::screen_hdr` (for `screen_display`, the
  first display that isn't a sub display; the page's note is given only for it) sends a
  `deep::Hdr` (range, white, monitor) with each frame (`OutputThread::submit_mapped`,
  `ScreenWindow::hdr` a redraw like `precision`). The loop keeps a `deep::Asking` (pure: what it
  asks for beyond its first format, from `format_capabilities` via `hdr_offered`, the pairs of
  `HDR_FORMATS` = `Rgb10a2Unorm`, `Rgba16Float` with `Bt2100Pq`/`Bt2100Hlg`; a format offered
  only in an HDR space is in `format_capabilities`, not `formats`) and draws in
  `Asking::want` (`surface_choice`: the range's pair, 10 bits first, unless the monitor is
  `Off`; else SDR as `surface_format`); a change reconfigures through `Ready::configure` (→
  `Gpu::try_configure` → `Gpu::configure`; wgpu-core refuses an unoffered colour space as a
  validation error, not a panic). **Refusals** (`render.rs::to_first`): a surface other than the
  first refused when asked for, or an HDR pair that stops configuring later (`acquire` finding
  `Ready` not ok, the device not lost: the system's HDR switched off), is swapped for the first;
  only where the first then configures is it counted (`Asking::struck`; a refusal of the
  surface, not of the window), the first drawn in until `RETRY_OTHER` (3 s) has passed. Where
  the first won't configure either (a display rearranging), nothing is counted and the surface
  stays in `config` for `Ready` to retry. A frame presented forgets a surface's refusals
  (`Asking::presented`), so only two refusals with no frame between give it up; choosing the
  range again on the page (`restore(None)`) or a new offer (`restore(Some(caps))`) asks for
  everything again. A 10-bit SDR surface that stops (a refused resize) is `Ready`'s to retry,
  as before HDR (`tries_first(.., stopped)` false); HDR refusals and the 10-bit format's are
  counted apart, so `SixteenTo10` keeps its 10-bit SDR. After the stopped-pair fallback the
  page's state is told and the job drawn on the SDR surface (no frame lost). What the display
  shows (`HdrShown`: `Sdr`, `Hdr(range)` (the monitor says HDR), `Unconfirmed(range)` (sent, the
  system can't say), `MonitorSdr`, `NotOffered`, `Refused`) is logged once on a change (a
  warning for the three fallbacks; a change of white level is logged too) and stored per slot
  (`render::HDR`, `output_hdr`, zeroed when a window starts); `app.rs` copies it into
  `UiState::output_hdr`, as `output_fps`. Only this computer's windows: a display on another
  computer of a show network gets no note on the main computer (its own page and log have it).
  **The present pass** encodes for the colour space as configured, never as asked
  (`Encode::of(config.color_space, white)`; `WindowKit::set_encode`, the uniform's z, w = mode,
  scale, rewritten on a change; `Shot::encode` a new picture): `clamp(v, 0, 1)`, the sRGB curve
  (IEC 61966-2-1; the composite holds sRGB-encoded values, which is what a non-sRGB surface
  format means and how Windows and macOS show SDR on the same monitor), BT.709 → BT.2020
  (`BT709_TO_2020`, BT.2087, rows; negative results zeroed), then PQ (ST 2084, light × white /
  10000) or HLG display-referred (BT.2408): display light E_d = light × white / 1000 for a
  1000-nit HLG monitor, BT.2100's inverse OOTF E_s = E_d · Y_d^((1 − 1.2)/1.2) (Y_d the BT.2020
  luma of E_d; black at Y_d = 0), then the OETF, so the monitor's own OOTF shows the same nits as
  PQ (203 nits is still 75% of the signal; sRGB 0.5 is 43.45 nits in both). The sRGB curve, not
  BT.1886's 2.4 (which BT.2408's mapping assumes for video): kept deliberately (the owner's
  ruling), and it lifts the deep shadows against a 2.4 reading: sRGB's linear toe gives code 5
  0.0015 of white where 2.4 gives 0.00008, so near-blacks come out brighter in HDR than a
  2.4-calibrated SDR monitor shows them; mid-tones and up differ little. Then the dither as at
  10 bits (dead zone 0) on `Rgb10a2Unorm`, none on `Rgba16Float`. Mode 0 (SDR) takes the old
  shader path unchanged. No scRGB (`ExtendedSrgbLinear`), no HDR metadata (wgpu sets none),
  nothing brighter than SDR white is made except from an EXR (0.38): in PQ/HLG the present pass
  takes `max(v, 0)` instead of `clamp(v, 0, 1)` (the same for every value ≤ 1, so 0.37's output
  is unchanged), decodes the sRGB curve past 1, and clips the light at the signal's top
  (`min(light, 1)`: PQ's 10000 nits, the HLG monitor's 1000) before PQ, or before the inverse
  OOTF for HLG; SDR still clamps at 1 (the clip rule, `media-and-streams.md` "EXR"). `encoded`
  (the CPU reference) does the same. Where a Mac shows PQ's SDR white (EDR maps the
  screen's own white) is unverified. **UI**: `ui.rs::range_row` below *Picture precision*
  ("Displays ▸ {name} ▸ Dynamic range ▸ {label}"), `add_enabled` only at 16 bits with
  `HDR_NEEDS_16_BITS` as hover and note, *SDR white* a `DragValue` (via `within`) and a "203"
  reset, the window's note (`HdrShown::note`, a warning colour where SDR is sent,
  `fell_back`, noted as "Displays ▸ {name} ▸ {note}").
  Tests: `deep_hdr_tests.rs`: PQ at 0/100/203/1000/10000 nits (0, 0.508078, 0.580690,
  0.751827, 1; codes 520, 594), rising, and its EOTF undoing it; HLG at 0, 1/12, 1, out of
  range, 75% at 203 nits; HLG greys and colours shown at PQ's nits after the monitor's OOTF
  (mid grey 43.45, not the scene-referred 31.9); the sRGB curve, matrix entries pinned (0.6274,
  0.3293, 0.0691, 0.8956), rows summing to 1, 709 red its first column; `MonitorHdr::of` over
  Windows on/off, a Mac's headroom (current 1 with potential 16 is on), nothing; the surface
  choice over offered lists (none, PQ only, HLG only, both, half float only) × the monitor's
  state, never at 8 bits or for `Other`, the notes; `Asking` over a window's life (struck,
  waiting, retried, forgotten once presented, given up after two in a row with 10-bit SDR kept,
  restored by the range and by a new offer, a stopped 10-bit surface left to `Ready`); on
  lavapipe the present pass into `Rgb10a2Unorm` (PQ 203, HLG 203, PQ 1000, HLG 80): every
  channel of a 256-code ramp and 16 colour patches the CPU reference's dithered code exactly,
  except within 0.01 of a rounding edge (and there within one; ties under 10%), SDR white at its
  level, back to SDR byte for byte; `Rgba16Float` undithered within 1e-3; the SDR present pass
  (8-bit with `DEAD`, 10-bit with none, a fade for fractions) code for code `dithered`, the same
  bytes after PQ and back. (Checked: a dither that rounds instead, and HLG without the inverse
  OOTF, each fail them.) `app::tests::a_monitors_window_is_asked_for_its_displays_hdr`;
  `ui/projection_tests.rs::dynamic_range_is_offered_at_16_bits_and_set_by_mouse` (both
  interfaces: greyed at 8, set at 16, written, the white level dragged and reset, the
  not-offered note shown from `UiState::output_hdr`, SDR unwritten). The ignored window test
  reads a real Xvfb window's `monitor_hdr` (`Unknown`) and asks it for PQ and HLG (told "not
  offered") and PQ on a monitor said to be out of HDR (told so), SDR sent, thread alive. Only
  simulated: no surface here offers HDR (Xvfb + lavapipe: `Bgra8Unorm` sRGB only) and no system
  here says a monitor is in HDR, so a PQ/HLG configure, a refusal by a real driver, the readings
  of Windows and a Mac, and how a real monitor shows the signal have never run. The page's note
  follows the control window's own redraws (nothing wakes an idle control window when the
  window's state changes).

## Camera alignment, 2D (gaps plan "Second round"; projection-plan 5.7 done in 2D)

  `src/align/` (pure but `camera.rs`; tried only in simulation). `patterns.rs`: per display black,
  white, then Gray-code columns and rows, MSB first, each with its inverse (`sequence`); sent as
  `strip`s (a W × 1, 1 × H or 1 × 1 RGBA picture stretched over the monitor: exact at texel
  centres). `decode.rs`: a bit is the brighter of a stripe picture and its inverse, trusted only
  when they differ by `min_contrast` and `ratio` of the pixel's range (white − black, or the
  coarse pairs' when black is brighter); reading stops at the first untrusted bit and the sample
  is the middle of that range (`Sample::spread`), kept up to `widest` 16 px. `fit.rs`:
  `SmoothMap` = robust homography (normalised weighted DLT on `calib::linalg`, IRLS Huber) + an
  80-node grid of trimmed local weighted linear fits; outlier and empty nodes filled harmonically
  (never past the values around); Catmull-Rom between nodes. `solve.rs`: both ways per projector
  (camera→projector for the mesh, projector→camera for the map); lit cells (8 px), holes filled;
  canvas = `largest_rectangle` one cell in, or user corners. Shares `r_k/Σr`: `r_k` = product,
  over the projector's fading `Sides` (a side that crosses the canvas inside another projector's
  light; all four when none does: alone, or a fill-in inside another), of (distance from that
  side / width or height)², plus `SPECK` (crossing edges share evenly, continuously). A
  polynomial: no ridges (the first version's distance field had a ridge along its medial axis, 0.027 off
  in a fill-in) and one unit for all (the first version gave a projector with no overlap edge
  weight 1 against pixels²: a fill-in's seam of 0.5). Part = box of the canvas where its share
  > 0; mesh 33×33 over it; `folds` counts every drawn cell (4×4 per cell through `Mesh::eval`)
  not turning the way the first turning cell does, NaN included; smoothed up to 50 times, else
  that display is left as it was in words. The blend map: each point's canvas point is found
  through the mesh the display draws (`drawn_from`, Newton on `Mesh::eval`; else where its light
  lands), clamped into the canvas (else an edge just outside bent the last cell); points with no
  reading take their neighbours' (`fill_grid`); a ramp spanning fewer than `NARROW_CELLS` (4)
  points (one over its steepest step) is named in the words (`narrowest_ramp`).
  `capture.rs`: the sequencer (pure; `Camera`, `Displays`). `NotStarted` waits for the camera's
  first frame (a camera just opened sends nothing yet; `camera_wait` at most) and keeps it, the
  show's picture, as the reference, so the first black waits for a change. `Showing` until
  `Displays::shown` (presented), else `show_wait` (5 s) stops it in words. `Changing`: `Blocks`
  (8 × 8 means, every other pixel) against the reference; a block counts past
  `max(Timing::noise (= decode min_contrast), 3 × floor)`, the floor the 99th percentile of block
  differences between two frames of the first black; white needs 0.2% of blocks, others a
  quarter of white's change. `Settling`: `latency`, then two frames in a row alike (≤ 0.2% of
  blocks; or `stripe_wait` since the change), the second taken. White with no change in
  `first_wait`: unseen, rest of that display skipped; an inverse with none in `stripe_wait`:
  finer bits of that axis skipped. No new frame for `camera_wait`: stops in words. `fail`/
  `cancel`/finish → `Displays::restore`. `take_done` hands a display's frames over when its
  sequence ends. `camera.rs`: FFmpeg `input_args` → gray rawvideo, `reaper::watch`, reader
  ("align-camera", `OnPanic`) and FFmpeg's last stderr line ("align-camera-said") in `error`; a
  reader that can't start kills FFmpeg; `end` kills and waits `END_WAIT` (5 s) at most on a
  thread. `session.rs`: `AlignUi` (in `UiState::align`), `Request`s, `Outcome` (decoded as
  `Arc`s), `apply` (Err with no display left; the shared picture's size kept, a shape that isn't
  the canvas's said with the size that would be; else a new "Aligned picture"). `sim.rs`: the rig
  (homography + bow + a Gaussian bump, a radial camera lens, vignetting, noise, gamma, blur, black
  level, occluder, black-only light) and `SimFeed` (`NEWQ_ALIGN_SIMULATE=1`).
  App (`app/align.rs`): `align_pass` (requests; `align_stop_reason`: `align_ui::refused`, another
  show (`UiState::show_epoch`), a display's monitor gone, changed or resized; the step; each
  handed-over display decoded on an "align-decode" thread; the solve on "align-solve" waiting for
  the decodes; the live frame to the UI; the reasons are the pure `stop_reason`). The camera is
  opened again when its `FeedKey` (camera, frame size, and for the simulated rig the displays'
  sizes) changes. `align_lists`: a covered monitor's list is only its pattern (a new texture per
  pattern; the one before is `held` on the monitor until it is in, so no black flash reads as a
  change) or nothing, mapped cleared, blend off (after the line-up
  crosses); it records each monitor's render slot and top-layer stamp (0 for black), and
  `Displays::shown` is every one of them `render::presented_top` (the stamp of the top layer of
  the picture that window's render thread last presented). Only this computer's displays with a
  window (any with the simulated camera: shown at once). Start is refused (`align_ui::refused`)
  in Show mode, on a follower and in Test Mode, and asks first while `Engine::is_active`.
  **Blend maps** (`blend::BlendMap`, `EdgeBlend::map`, an `Option<Arc<..>>`, so `EdgeBlend` is
  no longer `Copy`): up to `MAP_MOST` 3840 u16 shares, base64 in the show; one not understood
  is `BlendMap::kept` (its JSON, written back, never drawn: `is_valid` false, `has_map` false);
  bilinear in light × the edges' fade, `^(1/gamma)`; `is_off` counts a drawable map,
  `edges_off` doesn't, `is_unset` keeps a kept one; no lift with a map (the slider is greyed,
  `black_level_usable`). `BlendPass`'s map pipeline, shader and uniform are made at the first map
  (`map_kit`, a `OnceLock`): without one nothing new is compiled and the commands are 0.36's.
  `EdgeBlend::key` (bits and the map's `stamp`, from a counter: an address could be reused after
  Undo and Apply) keys a blend per pass (`stage_live`).
  `ui/network.rs` names a computer whose NewQ is `blend::MAPS_AFTER` (0.36.0) or older when the
  show has a map.
  **Brightness and colour match** (0.39; `blend::LightMatch`, `EdgeBlend::light`, an
  `Option<Arc<..>>` beside `map`): `gains` (a `BlendMap`: gains 0..1 on a grid; the solve makes
  it on the blend map's grid), `channels` (per-channel gains, unwritten at 1) and `matrix` (rows,
  in light, optional; terms kept within ±4). Serde: `light_serde` as `map_serde`; `WrittenLight`
  is `deny_unknown_fields`, so a later NewQ's richer match is kept whole and not half drawn;
  unwritten at None. `has_light` = valid and not `is_identity`; `is_off` counts it, `is_unset`
  keeps a kept one, `key` is `[u64; 5]` (its stamp last), `clamped` drops an invalid one.
  Reference: `blend::fade_grid` (map share × gain, sampled at the map's points when the grids
  differ), `mask_rgb`, `drawn_rgb` (fade with gains, then the matrix in light
  `(M s^γ)^(1/γ)`, below 0 is 0, not clipped at 1, then the lift). GPU (`BlendPass`): the gains
  are a multiply like the fade, drawn by `LIGHT_SHADER` (the map shader plus a channel vec4, one
  draw; `LightKit`, `light_kit` at the first match); the matrix needs the picture, so
  `composite` takes the lift's scratch route when `colouring` and `record_after` draws
  `COLOUR_SHADER` (matrix then lift; `ColourKit` with its own 80-byte uniform; the scratch's
  bind group for it made once in `LiftScratch::colour`). With no match nothing new is made and
  the commands and bytes are as before; with a match and a lift (no map) the plain uniform is
  written too (the lift reads it). Through the colour pass an 8-bit window reads its faded
  picture at 8 bits (near black a result can be steps off in signal, for no visible light).
  `ui/network.rs::light_matches_unknown_there` names a computer at `blend::LIGHT_AFTER`
  (0.38.0) or older when a display has one that draws. UI: `ui.rs` edge blend editor says it
  and *Remove* ("Displays ▸ {name} ▸ Remove the brightness and colour match").
  The solve (`align/light.rs`, pure): `read` (decode thread: per 8-px cell mean codes of black,
  white, the flats and white again; cells lit all over; up to 40 000 partly lit stripe pixels
  (white, black, stripe, inverse); the coarsest stripes' fully lit pixels against white
  (`stripe_drift`); the white's share at 250+; `response` fitted there, once, so *Use these
  corners* doesn't fit again). `response`: the camera's gamma (1.0-3.6) that makes stripe +
  inverse = white + black in light, worst 5% left out; the solve takes the projectors' fits
  together (gamma weighted by pixels, the worst misfit); misfit over 5% refuses ("not one
  curve"); too few pixels assumes 2.2 and says so. `solve_light` (from `solve`, when
  every fitted projector has readings; `Solved::light`): refuses in words for a clipped white
  (> 2%), a white-again ratio off by over `EXPOSURE_MOST` (3%) either way, or a stripe drift
  brighter by over 3% or darker by over `STRIPES_DARKER_MOST` (10%: with half the picture
  dark a real room bounces and a lens flares less light; checked before the fit, it spoils
  it). The figures after are worked out from the readings (at 100% "fully even" by making;
  the simulated truth was 0.93), worded so in the window and Apply. Thresholds untuned on any
  real camera; per projector its cells eroded one (an edge cell reads low), their
  luminance smoothed 3 × 3 and carried outward by `extend` (each step continues the slope,
  kept within the measured range, so a carried slope can't become a near-0 floor); a floor
  under `FLOOR_LOW` (40%) of the median is `LightSolved::warning` naming the projector whose
  light is most of it there;
  primaries `P` (columns, normalised to the white's luminance) from its cells in the canvas;
  a projector whose primaries the camera barely tells apart (`separation`: |det P| over the
  columns' lengths, under `SEPARATION_LEAST` 0.05) makes it brightness only, said ("doesn't see
  colour well enough"; `Readings::colour` only says how the feed was opened);
  target white the mean; channels `P⁻¹ w_t` over its largest (≤ 0.05 anywhere: left as is);
  matrix (only if every projector's R+G+B is its white within 5%): mean primaries moved towards
  white by the least λ (bisection to 0.9) with every `P⁻¹ T ≥ -0.005`, negatives dropped, scaled
  so a row adds to ≤ 1; per colour choice the wall `Σ share · f_k · L_k` per canvas cell (not
  smoothed: an overlap's ramp can be steep), `ratio = floor / W` (≤ 1), each display's gain map
  sampled at its blend grid's camera points (`LightOut`, collected in `solve`'s blend loop).
  `LightSolved::light_match(p, Choice)`: gains `ratio^match` (none at 0%), channels or matrix
  by `Colour`; None when identity. `evenness`, `factor` (the view), `delta_e` (CIE 1976 at
  equal luminance, camera RGB as linear sRGB). `session::apply` writes it (None when refused or
  not captured: an old one, made for an earlier warp, goes) and says the evenness.
  Capture: `Capture::with_light` appends `patterns::light_sequence` (Flat red, green, blue,
  `MID_GREY`, `Again`) per display, the first display's `Again` last of all; stripe frames are
  kept grey (`Frame::grey`). The sim (`sim.rs`): `Photometry` per projector (brightness,
  falloff, primaries, gamma), `colour` (RGB codes, each channel's own noise, luma from them),
  `exposure_change`, `wall_light` (the truth, before the camera); `Rig::demo` has unlike
  projectors. Tests: `align/light_tests.rs` (camera gamma 1.8/2.2/2.6 within 0.05; three
  projectors at 100% with channel gains: evenness 0.56 → 0.93 (≥ 0.9), whites ΔE 22 → 0.14
  (≤ 2), a mid grey as even; the matrix: whites ≤ 2, primaries ≤ 3 (red 44 → 2.6); Match 0/50/
  100% ordered, 0% none; exposure moved, followed the picture, clipped: refused; a grey camera:
  brightness only; a camera with 20% vignetting: 0.947 → 0.900 (the documented limit); through
  the sequencer; Apply), `blend.rs`/`show.rs` (sums, file), gpu.rs
  `a_light_match_draws_as_the_reference_says` and deep_tests
  `a_light_match_is_drawn_at_16_bits` (lavapipe), `ui/projection_tests.rs` (Remove by mouse),
  `ui/network_tests.rs`. Tried headless with the simulated camera (capture, solve, Match,
  colour, the after view, Apply). Never with a real camera or projector; the PQ/HLG present
  pass was not run with a match (it reads the same composite).
  Tests: `align/tests.rs` (through `Mesh::eval`/`share_at` against the rig's truth, up to the
  canvas's edge, with the largest step of a share between neighbouring points: two 1280×720
  through 1920×1080 RMS 0.05 px, max 0.73, sums within 0.002; three with user corners RMS ≤ 0.13,
  max 1.3, 0.003; occluded max 2.4 px in the hole, sums 0.011; fill-in 0.010, steps 0.027; lens
  and bump RMS 0.10, max 1.24; unseen named; black brighter than white; through the sequencer
  with a late camera), `capture.rs` (fakes: the first picture after a late camera, a noisy
  high-gain camera, unseen with noise, fine stripes, frames handed over, a camera that stops, a
  display that never presents, cancel restores), `camera.rs` (the test-pattern device; a missing
  one says FFmpeg's words), `blend.rs`/`show.rs` (map maths, kept maps), gpu.rs
  `a_blend_map_fades_as_the_reference_says` (lavapipe: within 2 steps; two complementary maps'
  light through gamma and 8 bits sums to 1 within 0.012; no map kit made without a map), ui
  tests (refused, asked, closed; Apply one undo step; the black-level slider), app/align.rs
  (`stop_reason`, `FeedKey`, each pattern's strip stretched over a 64 × 36 window on lavapipe
  pixel for pixel), deep_tests `a_window_says_which_top_layer_it_presented` (ignored: a real
  window under `xvfb-run`, its render thread's `presented_top` for a pattern, black, the pattern
  again). Not tested: a real camera or projector, `align_lists` itself in a running app with a
  projector monitor (Xvfb offers one monitor; `xrandr --setmonitor` doesn't add one), auto
  exposure.

## Camera alignment, 3D (gaps plan "Second round"; projection-plan 5.7 in 3D)

  `src/align/place.rs` (pure; tried only in simulation): each projector's place and lens on the
  3D stage from a capture. **Camera**: `solve_camera` = `calib::solve` on the operator's matched
  stage corners (`projector::AlignCamera::points`, `LinePoint`s on screens, through `calib::
  room_points`) with the still's pixels, throw free, shift fixed, from `guess` (the kept camera,
  `CameraFix::kept`, else `first_guess`: in front of the screens' mean +Z, far enough for
  `DEFAULT_FOV` 60°, looking at the middle of their box). `CameraFix` casts rays with
  `calib::ray` and projects with `calib::project_pose` (f64; `model::bearing`'s inverse).
  `CameraSolved::words`/`camera_refusal_words` are the camera's own words (Note::Flat says to
  enter the field of view). `stage_corners`: every visible screen's mesh corners, a room spot
  two screens share (within `SAME_CORNER` 1 mm) once. `dots_as_drawn` (*These dots are right*):
  every corner in the picture as the camera guess draws it, one whose dot is within `SAME_DOT`
  1 px of one matched left out. **Screens**: `Screens::of(scene)` turns the screen parts
  (surface Some, not lit: no venue, no bodies) into room triangles once, f64, in a box
  hierarchy (`build`: split at the median along the longest side, `LEAF` 8); `hit` walks it,
  `render3d::pick`'s Möller–Trumbore both faces (pinned against `pick` by
  `the_screens_ray_test_is_picks`), counting the triangles tried (`tested`, for the tests: a
  51 200-triangle screen costs under 200 a ray). **Pairs** (`correspondences`): the readings in
  a map by camera pixel (only those there are); grid every `step` (6) camera pixels; a node's
  projector pixel is a weighted affine fit (1/(spread²+1/12)) of the samples in a (2·`half`+1)²
  window (`fill` 60% present), kept when its RMS ≤ 2·spread + 0.5 (else an edge, a fold); twins
  (within 0.75 projector px of one kept: a camera finer than the projector; through a grid of
  projector pixels) go, else `calib`'s `SamePixel` would refuse; thinned to `most` (400) and a
  half again, every k-th in grid order, **before** any ray; then each node's ray must meet a
  screen (`missed`), not under cos `grazing` 0.26 (75°), and its four neighbours `half` px off
  must meet the same screen turned within `crease` (6°) with the node at their middle (5% +
  0.1 mm) (`edges`); a spot within 2 mm of one just kept goes; at most `most` kept. `rays`
  counts the rays cast. `stop` (an `AtomicBool`) is looked at every row and every node:
  `stopped`, and `place`/`place_all` return None. **Solve** (`place`): `Problem::new(projector,
  decoded.projector, points)` (lens as entered, start where it stands), `solve_robust`:
  `calib::solve` then up to `TRIM_ROUNDS` (4) refits with `trim` (off beyond 3 × the median
  error, never within 1.5 px) from the last pose; under `MIN_POINTS` (12) found or kept, or a
  refusal, is `Err` in words (`projector_refusal_words`). `Placed::words`: points used,
  RMS/worst, `before_px` (the same points where it stood), lens sentence
  (`Solution::lens_words`), notes in camera terms, how far it moves and turns. `targets(show,
  outcome.stage)`: projectors whose `display` was captured. `placing_key(show, ids)`: what
  placing depends on (each visible screen's id, placement and shape; which of `ids` are still
  there), never names or other projectors. `apply`: placement, `lens_onto`, `LineUp::before` if
  none, `solved` with `from_camera` = points used (points_key 0: never `is_current` for hand
  points; the hand points are kept, not replaced), `Stage3d::camera` = `KeptCamera::Known`; Err
  with none placed. **Stored**: `Stage3d::camera: Option<KeptCamera>`: `Known(AlignCamera)`
  (strict fields, `extra` for a later NewQ's) or `Kept(Value)`: one this NewQ can't read in
  whole (a later kind, one bad point) kept as written and written back, never used.
  `sim3d.rs`: `World` (screens, a `CameraFix`, `Lamp`s): `seen`, `lights` (in the picture ±2 px
  and its own ray meets the spot first), `to_projector`/`to_camera`; `Rig::in_world` feeds
  `Rig`'s per-pixel lookups from it (`prepare_world`: each camera pixel's spot once; reach from
  the median neighbour step), so `render` and `decode` run unchanged. `World::from_show` for the
  app's simulated camera: the camera at `first_guess` (so *These dots are right* is right) and
  each projector truly `TRULY_OFF` from the show's place.
  Session: `Outcome::stage` (every captured display's decode; the 2D `displays`/`decoded` leave
  out mapped projectors' displays, and with none left, or a 2D solve, first or again, that fails
  while a captured display is on the stage, the result is `Solved::none(words)`). The 2D Apply
  keeps the 3D part: with projectors on the stage the result becomes `Solved::none` with the
  stage's decodes. `PlaceUi` (`AlignUi::place`): the camera draft, fov, `set_up` (cleared with
  the rest by the app when a capture finishes, so *Use these corners* keeps the draft and a new
  capture starts again), `epoch` (another show starts it again), `screens` by `placing_key(show,
  [])` and the models' `key` (a model read later counts), `solved` by `camera_key` (points,
  pixels, fov, screens' key), `solves`, `dragging` (the camera is solved when a dot is let go),
  `placing`, `placed` (`PlacedRun` with `camera_key`, `stage_key` = `placing_key`, `epoch`),
  `note` (why Place didn't start, or stopped unexpectedly). `current_run`: the run shown and
  applied only for this show, the same `placing_key` (else said: place them again) and the
  camera as solved now (else not shown). `Request::Place`. App: `align_place` stops one under
  way and spawns "align-place" (`OnPanic`: Err, said) with the targets, solved camera, screens
  and a stop flag (`Placing` sets it when dropped: Cancel, the window closed, another Place);
  never returns without saying why (`note`); the answer is put in `PlaceUi::placed` by
  `align_pass`. Cancel and closing the window while placing send `Request::Cancel`. The
  simulated rig is the 3D world when every chosen display is a stage projector's
  (`FeedKey::stage` = `sim_stage_key`: surfaces and displays), kept in `AlignState::sim_world` so
  a projector truly stays put after Apply.
  UI (`ui/align_place.rs`, in the result under the 2D part, or alone): the still (no new
  preview) with every stage corner, hollow where the camera guess puts it, filled and numbered
  where matched; one drag over the picture takes the dot nearest where it starts (dots on top of
  each other all movable); *Field of view across*, *These dots are right*, *Clear the points*,
  the points (folded past 8), the camera's words, *Place the projectors*, each
  `Placed::words`, *Apply to the 3D stage* (`Action::PlaceOnStage`, in `edits_the_show`: one
  undo step; `current_run`). `candidates` offers a mapped projector's display, named with its
  projector. `stage_lineup::row_buttons` says "Placed by the camera alignment from N points" for
  `from_camera`. Tests: `align/place_tests.rs` (flat: pose to 2 cm/0.1°, rung Pose with the flat
  note, a projector aimed away named; walls at 80° and a curved screen with three projectors:
  Shift rung, 5 cm, 0.2°, throw 1%, under a pixel against the truth; the camera from six corners
  exact and from corners 3 px off; trimmed refit with every seventh point misread; screens vs
  `pick`; a 48 × 30 projector seen by a 1280 camera: no twins, placed; a model-sized screen tried
  under 200 triangles a ray; rays only for the budget, a stop stops before any; two screens
  sharing an edge: corners once, the dots solve; `placing_key`; no runs of spaces in the new
  files' strings), `ui/align_place_tests.rs` (whole window, both interfaces: dots taken, solved
  once, a new result of the same capture keeps them, Place asks, Apply one undo step; an answer
  for a camera since changed neither shown nor applied; a screen moved refused and said, renamed
  not; another show neither shows nor applies and starts again), `ui::tests::the_2d_apply_keeps_
  the_3d_part…`, `projector_tests::the_alignment_camera_…` (compat, kept whole, `shape_key`).
  Limits: pinhole camera, one camera, screens at home, venue light unused.

## Blend modes and masks (`src/layer_mix.rs`, `layer_mix_tests.rs`; Dec 2026)

  Model `show/masks.rs` (`show-and-engine.md`); engine `engine/masks.rs`; UI `ui/mask_ui.rs`
  and the preview's mask handles (`previews-and-ui.md`). **Colour space (decided):** blended on
  the picture as the compositor holds it, display-encoded (sRGB-curved) 0..1 values, at 8 bits
  and at 16 (`deep.rs`'s `Rgba16Float` holds the same encoded values; only the HDR present pass
  makes light of them): what Photoshop/AE/QLab/Watchout do by default, and a 50% grey Multiply
  halves what the audience sees. Results clamped 0..1, so 16-bit = 8-bit, only finer (an EXR's
  light past white under a blended layer is clipped there: documented).
  **Formulas** (`reference`, the CPU's; the shader's `fs` in `MIX_SHADER`, `mix_tail!`): W3C
  Compositing with opacity, `mix(u, B(s, u), a)` for Multiply, Screen, Overlay, Lighten, Darken,
  Difference; Add and Subtract are `u ± s·a` (light added/taken: plus-lighter, so a fade fades the
  light); `s` the layer's colour unmultiplied, `a` its alpha × opacity × masks, `u` under it.
  **No fixed-function blending, on purpose:** a float target doesn't clamp (Add past 1, Subtract
  below 0 before the edge blend and present pass), Min/Max aren't `mix` at partial alpha, and
  Overlay/Difference can't be done; one path makes 8 and 16 bits the same.
  **The common path, exactly:** `LayerMix::is_plain` (Normal, no shape, no mask picture) draws
  with the caller's plain pipeline; `MixKit::record`'s no-blend branch records the same pass
  commands `Gpu::composite` always did (one pass, the plain pipeline set first, each layer drawn,
  the edge blend in it); no pipeline or texture is made (`MixKit::made() == (0, 0)`: test). The
  plain `fs` is `shade(in)` premultiplied: the same sums, the same pixels. What does change for
  it: a small `Vec` of the layers per composite, `let_go`'s one atomic load, and the uniform
  written is 144 bytes larger (176 since the wipes' two rows) (`LayerUniform::mix`, `MixUniform`, before `mx`, so `used()` still
  cuts the mesh; read only by the mix pipelines). Measured on lavapipe (`--bench-video --gpu`,
  4 layers): p50 55.3 ms against 54.6 ms before, within its noise.
  **Warm-up:** `Compositor::pipeline` notes each format drawn in (`MixKit::note_format`); while the
  show has a blended or masked cue (`show_mixes`) `App::update_outputs` runs `MixKit::warm` on a
  "mix-warm" thread when `needs_warming`, so no output compiles them at the first such frame;
  pipelines are compiled outside the lock. **Scratch** is keyed by slot, format and size (the 3D
  stage's feeds share `Slot::Stage`), let go `KEEP_UNUSED` after its last use, also from the plain
  path (`let_go`, no lock while none is kept), at most `SIZES_KEPT` (2) sizes a slot and format,
  the least lately used going (a preview being resized). App texture keys beside an instance's:
  `mask_key` (63), `card_key` (62: a mask file's card), `next_mask_key` (61: a mask picture of a
  new size, swapped in once filled, the old one shown till then); `instance_of` strips them.
  `warm` lets go of `warming` by a drop guard. **Codes:** `mix.z` 3 = a track matte not up
  (nothing; all of it inverted), 4 = a mask file not read yet (nothing, inverted or not). A
  blended layer's fragment with no alpha writes back what is under it untouched (light past
  white kept); the feather's least is one display pixel (`fwidth`), not one texel.
  **Masked layer (Normal):** the *over* pipeline (`MIX_SHADER`'s `fs`, premultiplied blending),
  in the same pass: `cover` = shape × mask picture. Shape (`shape_cover`): in the picture's uv
  (uncropped texture uv: it moves/scales/turns/crops with the cue), signed distance in the
  picture's pixels (rectangle exact; ellipse `(1-k)·k/|∇|`, exact for a circle), feather
  `smoothstep(-f/2, f/2, d)` with `f = max(feather·min(W, H), 1 px)`, invert. Mask picture
  (`mask_at`, group 1 = three planes and a sampler: `LayerTexture::mask_group`, made once per
  texture): `mix.z` 1 = at the cue's uv (a mask file's texture, stretched over the picture),
  2 = at the canvas through `mm0/mm1` (a track matte: `canvas_to_picture` undoes the matte's
  `layer_placement`, three points of an affine map; outside its rect 0; its `uvr`; × its
  opacity), 3 = not there (0; 1 inverted). Light = BT.709 luma × alpha; Alpha = alpha; the
  matte's texture mode (RGBA, YUV with its rows, Hap Q) as `layer_at`. A matte's colour, fx and
  masks are not applied.
  **Blended layer:** its frame goes through the slot's `Scratch` (picture: RENDER_ATTACHMENT +
  COPY_SRC + TEXTURE_BINDING; copy: COPY_DST + TEXTURE_BINDING; per `(slot, format)`, kept while
  used, let go after `KEEP_UNUSED` 10 s at the next ask, made again at a new size): layers under
  the first blended one into the picture; per blended layer, `copy_texture_to_texture` picture →
  copy, a pass that `Load`s the picture and draws the layer with the *read* pipeline (no fixed
  blending: `textureLoad(under, pos)` of the copy, writes `mix`'s result and `a + d.a(1-a)`),
  then the layers up to the next blended one; last, one pass into `drawn_into` (the target or
  the lift's scratch): the *blit* (`BLIT_SHADER`), the layers above the last blended one, and
  `after` (the edge blend). Cost: one full-frame copy per blended layer, one blit a frame, and
  two target-sized textures per slot while one plays. One texture is drawn once a frame per
  slot (one uniform per slot): a test drawing the same texture twice in one frame is wrong.
  **Where it applies:** every `Gpu::composite(_past_white)` (windows at 8/16 bits, streams,
  mapped/MPCDI canvases, the 3D stage's feeds: `stage_render_tests::a_displays_blend_modes_
  and_masks_are_on_its_screen`) and paced previews (`OutputPreview::prepare_paced` records through
  `PreviewCache::kit`). A preview straight into egui's pass can't read under a layer: one with a
  mixed layer (`OutputPreview::mixes`) always takes the paced route, at `full_pace` while the
  governor gives the full rate (its pace otherwise: governed as before).
  **Shot:** `LayerShot::mix` (`LayerMix::shot`: blend, safe shape numbers, the mask texture's or
  matte's stamp, placement and opacity), so a mask edit or a matte's new frame is a new picture.
  **App** (`app.rs`): `Mixed::of` builds each `OutputLayer::mix` from `LayerRef::mix`; a mask
  file's picture is uploaded into `textures` under `mask_key(instance)` (top bit; `instance_of`
  in every `retain`), dropped when the cue no longer names a file; `Mixed::resolve` gives a track
  matte's layer (`LayerRef::is_matte`, found by `engine::masks::find_mattes`: the latest instance
  of the cue named, on the same display) to the layers that take it and leaves it out.
  Tests (lavapipe): every mode × three colour pairs × opacity 1 and ½ at 8 and 16 bits within a
  step of `reference`; plain draws make nothing and a mask over all is byte-identical; a stack
  with two blended layers and plain ones between; a blended layer changes only where it is; four
  shapes (feathered, hard, inverted) against `shape_reference` within 2 levels; luma/alpha/
  inverted mask pictures; a missing one; a track matte at two opacities; a mask moved with its
  picture; the matte's rows undo `layer_placement`; naga HLSL/MSL of `MIX_SHADER` and the blit.
  Not done: a track matte's own effects; a mask per display or sub display; keyframes for the
  mask (it follows the picture's own; a mask's numbers would need `Motion`-style tracks and the
  timeline lanes, `timeline.md`: not straightforward, so left); measured only on lavapipe.

## Wipes (`show/wipes.rs`, `layer_mix.rs`; Dec 2026)

  A wipe is one more term of `cover` in `MIX_SHADER` (the masks' *over*/*read* pipelines, no new
  pipeline or pass): `LayerMix::wipe` (`show::WipeAt`: shape, resolved direction, soft edge,
  progress 0..1), `MixUniform::wipe`/`wdir` (two vec4 after `mb`, before the mesh: shape code 1
  line, 2 iris, 3 clock; progress; soft; the canvas's width/height; a line's steps across/down
  (-1/0/1), 1 for an iris closing or a clock anticlockwise). **In the display's canvas frame**
  (`in.canvas`, 0..1 across the display, under the mesh warp and corner pin like the track matte),
  not the picture's: a picture smaller than its display is wiped where it is. `wipe_place` gives
  where a point is along the travel (line: the steps' share; iris: distance from the middle in
  square measure over the corner's, so round on any display; clock: the angle from twelve
  o'clock, clockwise as seen, y down) and one display pixel in that measure, from
  `fwidth(in.canvas)` taken at the top of `fs` with `least` (uniform control flow; analytic, so
  the clock's seam has no fwidth spike); `wipe_cover` = `1 - smoothstep(e - f, e, d)` with
  `f = max(soft, pixel)`, `e = progress·(1+f)`: exactly 0 at 0 and exactly 1 at 1 (byte-identical
  to the plain draw: test). Inverted (`WipeAt::inverse`, `wdir.w`: what the wipe covers):
  `smoothstep(e - f - pixel, e - f, d)`, so it is taken off a pixel inside the soft edge's inner
  end, where the wipe is whole: an opaque wipe over an opaque cover never shows what is under
  both (test), and an alpha/letterboxed incoming picture shows nothing old behind its edge. The
  wipe multiplies with the shape and picture masks. The clock's very middle is twelve o'clock
  (`atan2(0, 0)` guarded). `is_plain` is false only while a wipe is under way (the engine drops
  it at 1), so the layer is plain again after; `MixShot` carries the `WipeAt`, so a still being
  wiped is a new picture each frame; `show_mixes` counts a cue whose transition is a wipe (warmed
  ahead); `Mixed::of` gives no wipe to a card (`carded`); previews with a wiping layer take the
  paced route as any mixed layer (`OutputPreview::mixes`). `wipe_reference` is the CPU's sum.
  Tests (`layer_mix_tests.rs`, lavapipe): every shape × way × hard/soft × five points along,
  every pixel within 2.5/255 of the reference at 8 and 16 bits; nothing at 0 and the plain
  picture at 1, byte for byte; a wipe with a shape mask; the inverse over another at 8 and 16 bits (no band, all at
  0, the sums alone); the clock's middle (CPU, and drawn at an odd size so a pixel is on it);
  what each wipe means (halves, corners, a round iris on 16:9, a
  soft ramp); plain again without one. The naga HLSL/MSL test covers the new WGSL.
