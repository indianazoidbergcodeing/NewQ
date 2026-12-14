//! GPU setup and the output compositor, which draws video/image layers with
//! opacity onto output windows.

use crate::color;
use crate::fx::VideoFx;
use crate::media::ffmpeg::ColorMatrix;
use crate::media::hap::HapFormat;
use crate::mesh::{self, Mesh};
use crate::show::{ColorAdjust, EdgeBlend, Fit, LayerTransform};
use anyhow::{Result, anyhow};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use winit::window::Window;

/// Whether the graphics device has gone (a driver reset or crash, the card
/// removed). Everything made on it is then useless and must be rebuilt.
#[derive(Default)]
pub struct DeviceLost(parking_lot::Mutex<Option<String>>);

impl DeviceLost {
    /// Start watching `device`, and keep its errors out of the log once it
    /// has gone (every call on it fails then). An error in the GPU's drivers
    /// is logged, not a reason to take the whole program down: the default is
    /// to panic the thread that hit it.
    fn watch(device: &wgpu::Device) -> Arc<DeviceLost> {
        let lost = Arc::new(DeviceLost::default());
        let seen = lost.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            if seen.why().is_none() {
                log::error!("GPU error: {e}")
            }
        }));
        let reported = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            log::error!("GPU device lost ({reason:?}): {message}");
            reported.set(format!("{reason:?}: {message}"));
        });
        lost
    }

    fn set(&self, why: String) {
        self.0.lock().get_or_insert(why);
    }

    pub fn why(&self) -> Option<String> {
        self.0.lock().clone()
    }
}

/// The graphics adapter the windows draw with (the latest, after a rebuild),
/// for the Test Mode report.
static GPU_NAME: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);

pub fn gpu_name() -> Option<String> {
    GPU_NAME.lock().clone()
}

/// Set while the windows draw with a software renderer (`adapters`): the
/// status bar, the computer's status report and Test Mode say so.
static SOFTWARE: parking_lot::Mutex<Option<crate::adapters::SoftwareDrawing>> =
    parking_lot::Mutex::new(None);

/// A graphics device has been lost in this run (the software warning then
/// says the card was lost, not that there never was one).
static LOST_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This computer's windows are drawn in software, and with what.
pub fn drawing_in_software() -> Option<crate::adapters::SoftwareDrawing> {
    SOFTWARE.lock().clone()
}

/// Note that the graphics device was lost (`app.rs::watch_gpu`).
pub fn note_device_lost() {
    LOST_ONCE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A graphics device has been lost this run (`note_device_lost`).
pub fn lost_this_run() -> bool {
    LOST_ONCE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The instance the windows' devices come from. A new one for each rebuild
/// after a loss: on Windows an instance's list of adapters is the one the
/// system had when it was made, so an old one never sees the card come back.
/// DX12 on Windows (Vulkan drivers there can stall acquiring frames for
/// occluded windows). `WGPU_BACKEND=vulkan` etc. overrides this.
pub fn instance_for(display: Option<winit::event_loop::OwnedDisplayHandle>) -> wgpu::Instance {
    let mut desc = match display {
        Some(d) => wgpu::InstanceDescriptor::new_with_display_handle(Box::new(d)),
        None => wgpu::InstanceDescriptor::new_without_display_handle(),
    };
    if cfg!(windows) {
        desc.backends = wgpu::Backends::DX12;
    }
    wgpu::Instance::new(with_env(desc))
}

/// Every instance's settings, then the `WGPU_*` environment's. wgpu's default in a
/// debug build (the tests, CI's self-test) has `DEBUG`, which names every object
/// through `VK_EXT_debug_utils`, a call that goes through the Vulkan loader's own
/// code each time; a release build never had it. In CI that call was one of two
/// places the test program crashed while another test's instance had the loader
/// unload a driver (the cause, met in CI by `VK_DRIVER_FILES`; see
/// `.claude/notes/flaky-tests.md`), so it is off in every build. `WGPU_DEBUG=1`
/// turns it back on, for labels in a GPU debugger.
pub(crate) fn with_env(mut desc: wgpu::InstanceDescriptor) -> wgpu::InstanceDescriptor {
    desc.flags.remove(wgpu::InstanceFlags::DEBUG);
    desc.with_env()
}

/// The hardware graphics adapters the system offers now (their names), from
/// a fresh instance: for the look for the card while drawing in software.
/// Can take a while (and on a driver reset, longer): never on the main thread.
pub fn hardware_offered() -> Vec<String> {
    let instance = instance_for(None);
    let offers: Vec<crate::adapters::Offer> =
        pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
            .iter()
            .map(|a| crate::adapters::Offer::of(&a.get_info(), true))
            .collect();
    crate::adapters::hardware(&offers)
        .into_iter()
        .map(|o| o.name.clone())
        .collect()
}

/// What NewQ has asked the graphics card for, in MB (what wgpu has allocated:
/// textures and buffers), as the main loop last looked; `u64::MAX` until it
/// has, or where the graphics backend can't say. A leak on the card shows here
/// and in no process's memory figure.
static GPU_ALLOCATED_MB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

pub fn gpu_allocated_mb() -> Option<u64> {
    match GPU_ALLOCATED_MB.load(std::sync::atomic::Ordering::Relaxed) {
        u64::MAX => None,
        mb => Some(mb),
    }
}

/// Shared GPU context. Cheap to clone; render threads each hold a copy.
#[derive(Clone)]
pub struct Gpu {
    pub lost: Arc<DeviceLost>,
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub compositor: Arc<Compositor>,
    /// Submits share it; a surface's configure has it alone. Configuring waits
    /// for the device to go idle and fails if any thread submits meanwhile
    /// (wgpu's "Failed to wait for GPU to come idle"): on a Mac whose external
    /// display went off, the control window was left undrawn for 34 s by the
    /// main thread's and the output threads' submits.
    pub gate: Arc<parking_lot::RwLock<()>>,
}

impl Gpu {
    /// Create the GPU context, using `window` to pick a compatible adapter.
    /// A hardware adapter always wins over a software renderer (`adapters`);
    /// with `allow_software` false, finding only a software one is an error
    /// (a rebuild after a loss gives the card a moment to come back).
    pub fn new(
        instance: wgpu::Instance,
        window: Arc<Window>,
        allow_software: bool,
    ) -> Result<(Gpu, wgpu::Surface<'static>)> {
        let surface = instance.create_surface(window)?;
        // Every graphics card the system offers, for the log: on a laptop with
        // two, a display wired to the other one is drawn across to it.
        let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
        let mut offers = Vec::new();
        for a in &all {
            let i = a.get_info();
            let draws = a.is_surface_supported(&surface);
            log::info!(
                "graphics adapter offered: {} ({:?}, {:?}){}",
                i.name,
                i.device_type,
                i.backend,
                if draws {
                    ", can draw to the main window"
                } else {
                    ""
                }
            );
            offers.push(crate::adapters::Offer::of(&i, draws));
        }
        // WGPU_POWER_PREF=low selects the integrated GPU on hybrid laptops.
        let power =
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance);
        let first = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: power,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .ok();
        let first_offer = first
            .as_ref()
            .map(|a| crate::adapters::Offer::of(&a.get_info(), true));
        let adapter = match crate::adapters::better(
            first_offer.as_ref(),
            &offers,
            power == wgpu::PowerPreference::LowPower,
        ) {
            Some(i) => {
                log::warn!(
                    "wgpu offered {}; taking {} instead (a graphics card before a software renderer)",
                    first_offer
                        .as_ref()
                        .map_or("no adapter", |o| o.name.as_str()),
                    offers[i].name
                );
                all[i].clone()
            }
            None => first.ok_or_else(|| anyhow!("no suitable GPU adapter"))?,
        };
        let info = adapter.get_info();
        let software = crate::adapters::Kind::of(info.device_type, &info.name).is_software();
        if software && !allow_software {
            return Err(anyhow!(
                "only a software renderer is offered ({})",
                info.name
            ));
        }
        log::info!("GPU (the one used): {info:?}");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("newq"),
                // Hap's textures are block compressed, which most cards (and
                // Metal on a Mac) can read; the rest decode Hap as other video.
                required_features: features_for(&adapter),
                required_limits:
                    wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                ..Default::default()
            }))?;
        // Only now that it is the one used (a failed request leaves the
        // status as it was).
        *GPU_NAME.lock() = Some(format!(
            "{} ({:?}, {:?})",
            info.name, info.backend, info.device_type
        ));
        *SOFTWARE.lock() = software.then(|| crate::adapters::SoftwareDrawing {
            adapter: info.name.clone(),
            lost: LOST_ONCE.load(std::sync::atomic::Ordering::Relaxed),
        });
        crate::media::video::set_bc_supported(
            device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        );
        let lost = DeviceLost::watch(&device);
        let compositor = Arc::new(Compositor::new(&device));
        Ok((
            Gpu {
                lost,
                instance,
                adapter,
                device,
                queue,
                compositor,
                gate: Arc::default(),
            },
            surface,
        ))
    }

    /// Note how much the graphics card has been asked for (see `gpu_allocated_mb`).
    pub fn note_allocated(&self) {
        let mb = self
            .device
            .generate_allocator_report()
            .map_or(u64::MAX, |r| r.total_allocated_bytes >> 20);
        GPU_ALLOCATED_MB.store(mb, std::sync::atomic::Ordering::Relaxed);
    }

    /// Let go of the memory of the texture uploads made so far. `write_texture`
    /// keeps each upload's staging copy until the next `submit`, and nothing
    /// else submits while no window is being drawn.
    pub fn flush_uploads(&self) {
        self.submit(std::iter::empty());
    }

    /// `queue.submit`, never while a surface is being configured.
    pub fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        cmds: I,
    ) -> wgpu::SubmissionIndex {
        let _shared = self.gate.read();
        self.queue.submit(cmds)
    }

    /// `surface.configure`, with no submit from another thread in the middle
    /// of its wait for the device to go idle.
    pub fn configure(&self, surface: &wgpu::Surface, config: &wgpu::SurfaceConfiguration) {
        let _alone = self.gate.write();
        surface.configure(&self.device, config);
    }

    /// Configure once and say whether it took: a configure that fails leaves
    /// the surface unusable (wgpu panics on the next `get_current_texture` of
    /// a surface never configured), and one on a lost device fails silently.
    pub fn try_configure(
        &self,
        surface: &wgpu::Surface,
        config: &wgpu::SurfaceConfiguration,
    ) -> bool {
        if self.lost.why().is_some() {
            return false;
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.configure(surface, config);
        pollster::block_on(scope.pop()).is_none() && self.lost.why().is_none()
    }

    /// It draws with a software renderer (`adapters::Kind::Software`).
    pub fn is_software(&self) -> bool {
        let i = self.adapter.get_info();
        crate::adapters::Kind::of(i.device_type, &i.name).is_software()
    }

    /// A GPU with no window (for the benchmark and the tests), if this machine has
    /// one, or a software one. Not tied to a surface.
    pub fn headless() -> Option<Gpu> {
        Self::headless_asking(features_for)
    }

    /// Tests: `headless`, its device not asked for 16-bit textures (a card
    /// without them, as after a rebuild on another adapter).
    #[cfg(test)]
    pub fn headless_without_deep() -> Option<Gpu> {
        Self::headless_asking(|a| features_for(a) - wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    }

    fn headless_asking(features: fn(&wgpu::Adapter) -> wgpu::Features) -> Option<Gpu> {
        let instance = wgpu::Instance::new(with_env(
            wgpu::InstanceDescriptor::new_without_display_handle(),
        ));
        let adapter =
            pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::from_env()
                        .unwrap_or(wgpu::PowerPreference::HighPerformance),
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    apply_limit_buckets: false,
                }),
            )
            .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("headless"),
            required_features: features(&adapter),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .ok()?;
        let compositor = Arc::new(Compositor::new(&device));
        Some(Gpu {
            lost: DeviceLost::watch(&device),
            instance,
            adapter,
            device,
            queue,
            compositor,
            gate: Arc::default(),
        })
    }

    /// Whether the device reads 16-bit textures (`R16Unorm`, `Rgba16Unorm`):
    /// films of more than 8 bits are decoded at 10 for a 16-bit display.
    pub fn reads_deep(&self) -> bool {
        self.device
            .features()
            .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    }

    /// Whether the device reads block-compressed textures (Hap).
    pub fn reads_bc(&self) -> bool {
        self.device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
    }

    /// A surface configuration in a non-sRGB format, so that blending (fades and
    /// crossfades) happens in gamma space like a video mixer. None if this
    /// adapter can't draw to the surface at all (it reports no formats), as
    /// can happen for a window on a display driven by another graphics card.
    /// Configure a surface and say whether it took. Configuring waits for the
    /// device to go idle, which fails if another window is in the middle of a
    /// frame, so a window opened while the others are drawing tries again.
    pub fn configure_checked(
        &self,
        surface: &wgpu::Surface,
        config: &wgpu::SurfaceConfiguration,
    ) -> bool {
        for attempt in 0..40 {
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            self.configure(surface, config);
            if pollster::block_on(scope.pop()).is_none() {
                return true;
            }
            log::debug!("surface not configured (try {attempt}); trying again");
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    }

    pub fn surface_config(
        &self,
        surface: &wgpu::Surface,
        size: (u32, u32),
    ) -> Option<wgpu::SurfaceConfiguration> {
        let caps = surface.get_capabilities(&self.adapter);
        log::info!(
            "surface supports formats {:?}, alpha {:?}, present {:?}",
            caps.formats,
            caps.alpha_modes,
            caps.present_modes
        );
        // Which colour spaces (HDR's PQ and HLG among them) the monitor's
        // system offers: what a display set to HDR can be sent in
        // (`deep::hdr_offered`).
        let spaces: Vec<String> = caps
            .format_capabilities
            .iter()
            .map(|f| format!("{:?}: {:?}", f.format, f.color_spaces))
            .collect();
        log::info!("surface colour spaces: {}", spaces.join("; "));
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())?;
        Some(wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.0.max(1),
            height: size.1.max(1),
            // Each window presents from its own thread, so blocking on vsync is fine.
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes.first().copied()?,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LayerUniform {
    /// x0, y0 (top-left), x1, y1 (bottom-right) in NDC.
    rect: [f32; 4],
    opacity: f32,
    mode: u32,
    /// Whether the chroma key is on (0 or 1).
    key_on: u32,
    /// 1: a half-float layer keeps light past SDR white (a draw for an HDR
    /// present pass, `Gpu::composite_past_white`); 0: clipped at white.
    past_white: u32,
    /// YUV→RGB rows: (y, u, v, offset).
    r: [f32; 4],
    g: [f32; 4],
    b: [f32; 4],
    /// Canvas → screen homography rows (see [`corner_pin`]).
    h: Homography,
    /// Canvas → the output's display or sub display, for clipping to its edges.
    pin: Homography,
    /// The cue's own placement: rows (m00, m01, tx) and (m10, m11, ty) applied
    /// to the layer's NDC corners (see [`layer_placement`]).
    xf: [[f32; 4]; 2],
    /// The part of the texture drawn: u0, v0, u1, v1.
    uvr: [f32; 4],
    /// Colour adjustment rows: (r, g, b, offset) (see [`color::color_matrix`]).
    cm: [[f32; 4]; 3],
    /// The key: (cb, cr, tolerance, softness) and (mask r, g, b, spill)
    /// (see [`color::key_uniforms`]).
    kc: [f32; 4],
    ks: [f32; 4],
    /// The mesh warp: cells drawn per side of the layer (1 without a mesh),
    /// whether a mesh is on, and its columns and rows.
    grid: [u32; 4],
    /// Where the mesh sees the picture, for a display showing part of a
    /// bigger one: (left, top, 1 / width, 1 / height) of the part.
    slice: [f32; 4],
    /// Picture effects: (blur radius, sharpen, block size, negative), and
    /// (vignette, its softness, 1 / texture width, 1 / texture height)
    /// (see [`VideoFx`]).
    fx0: [f32; 4],
    fx1: [f32; 4],
    /// The blend mode and masks (`layer_mix::MixUniform`): read only by the
    /// mix pipelines (`layer_mix::MixKit`), never by the plain one.
    mix: crate::layer_mix::MixUniform,
    /// The mesh, last, so a layer with none (or a small one) writes only
    /// what it uses (`LayerUniform::used`): where the mesh's columns and
    /// rows lie across the picture,
    mx: [[f32; 4]; LINE_VECS],
    my: [[f32; 4]; LINE_VECS],
    /// and its points, two to a row of four numbers.
    mesh: [[f32; 4]; MESH_VECS],
}

impl LayerUniform {
    /// The bytes the shader reads for this layer: all but the mesh without
    /// one, else up to its last point.
    fn used(&self) -> &[u8] {
        let all = bytemuck::bytes_of(self);
        if self.grid[1] == 0 {
            return &all[..std::mem::offset_of!(LayerUniform, mx)];
        }
        let points = (self.grid[2] * self.grid[3]) as usize;
        let vecs = points.div_ceil(2).min(MESH_VECS);
        &all[..std::mem::offset_of!(LayerUniform, mesh) + vecs * 16]
    }
}

/// Room in the shader for where `MAX_LINES` lines lie, four to a vector.
const LINE_VECS: usize = mesh::MAX_LINES.div_ceil(4);
/// Room in the shader for a mesh of `MAX_LINES` by `MAX_LINES` points, two
/// to a vector.
const MESH_VECS: usize = (mesh::MAX_LINES * mesh::MAX_LINES).div_ceil(2);
/// How finely a layer is cut up to follow a mesh, per side, for a mesh of
/// up to 9 lines either way (0.29's largest).
pub const MESH_CELLS: u32 = 48;

/// How finely a layer is cut up to follow a mesh of `lines` lines (its
/// most either way): `MESH_CELLS` up to 9 (as before), then four cells
/// between lines, so a 33 × 33 mesh's curves are followed as closely.
pub fn mesh_cells(lines: usize) -> u32 {
    if lines <= 9 {
        MESH_CELLS
    } else {
        (4 * (lines.saturating_sub(1)) as u32).max(MESH_CELLS)
    }
}

/// The compositor's shader up to its fragment entry point: the uniform, the
/// bindings of group 0, the vertex stage and `shade` (a layer's colour and
/// alpha, not yet multiplied). `SHADER` ends it with the plain `fs`;
/// `layer_mix::MIX_SHADER` with the one that blends and masks.
macro_rules! shader_head {
    () => {
        r#"
struct Params {
    rect: vec4<f32>,
    opacity: f32,
    mode: u32,
    key_on: u32,
    past_white: u32,
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
    // Corner pin: maps output-canvas coordinates (0..1) to screen coordinates (0..1).
    h0: vec4<f32>,
    h1: vec4<f32>,
    h2: vec4<f32>,
    // The output's own corner pin: canvas to its display or sub display (0..1).
    c0: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
    // The cue's own transform on the NDC rect: rows (m00, m01, tx), (m10, m11, ty).
    x0: vec4<f32>,
    x1: vec4<f32>,
    // Texture sub-rectangle drawn (crop): u0, v0, u1, v1.
    uvr: vec4<f32>,
    // Colour adjustment: rows (r, g, b, offset).
    cm0: vec4<f32>,
    cm1: vec4<f32>,
    cm2: vec4<f32>,
    // Chroma key: (cb, cr, tolerance, softness), and (mask rgb, spill).
    kc: vec4<f32>,
    ks: vec4<f32>,
    // Mesh warp: (cells per side, mesh on, columns, rows), where its columns
    // and rows lie, and its points two to a vector.
    grid: vec4<u32>,
    // Where the mesh sees the picture: (left, top, 1 / width, 1 / height).
    slice: vec4<f32>,
    // Picture effects: (blur radius, sharpen, block size, negative), and
    // (vignette, softness, texel width, texel height).
    fx0: vec4<f32>,
    fx1: vec4<f32>,
    // The blend mode and masks (layer_mix.rs): (blend, shape, mask picture,
    // its texture's kind), the shape, (feather, inverts, channel), the track
    // matte's place (two rows, its opacity), its part of its texture, and its
    // YUV rows. Only the mix pipelines read them.
    mix: vec4<u32>,
    shape: vec4<f32>,
    mflags: vec4<f32>,
    mm0: vec4<f32>,
    mm1: vec4<f32>,
    muvr: vec4<f32>,
    mr: vec4<f32>,
    mg: vec4<f32>,
    mb: vec4<f32>,
    // A wipe under way: (shape, how far, soft edge, canvas width / height)
    // and (a straight edge's steps, the second way of an iris or clock,
    // 1 for what a wipe covers).
    wipe: vec4<f32>,
    wdir: vec4<f32>,
    // The mesh, last (only what is used is written).
    mx: array<vec4<f32>, 9>,
    my: array<vec4<f32>, 9>,
    mesh: array<vec4<f32>, 545>,
};
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var t0: texture_2d<f32>;
@group(0) @binding(2) var t1: texture_2d<f32>;
@group(0) @binding(3) var t2: texture_2d<f32>;
@group(0) @binding(4) var s: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Position on the output canvas (0..1), for clipping to the pinned shape.
    @location(1) canvas: vec2<f32>,
    // Homogeneous position on the output's display or sub display, for clipping to
    // its edges. Linear in the canvas position, so it interpolates exactly.
    @location(2) display: vec3<f32>,
};

// The mesh, as mesh.rs works it out: a cubic Hermite spline through the
// points, one axis and then the other.
fn mesh_node(c: i32, r: i32) -> vec2<f32> {
    let cols = i32(p.grid.z);
    let rows = i32(p.grid.w);
    let idx = u32(clamp(r, 0, rows - 1) * cols + clamp(c, 0, cols - 1));
    let v = p.mesh[idx / 2u];
    return select(v.xy, v.zw, (idx & 1u) == 1u);
}

fn mesh_kx(k: i32) -> f32 {
    let c = clamp(k, 0, i32(p.grid.z) - 1);
    return p.mx[c / 4][c % 4];
}

fn mesh_ky(k: i32) -> f32 {
    let c = clamp(k, 0, i32(p.grid.w) - 1);
    return p.my[c / 4][c % 4];
}

fn hermite(ka: f32, kb: f32, kc: f32, kd: f32,
           a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>, u: f32) -> vec2<f32> {
    let h = kc - kb;
    let t = (u - kb) / h;
    let t2 = t * t;
    let t3 = t2 * t;
    let mb = (c - a) / (kc - ka);
    let mc = (d - b) / (kd - kb);
    return (2.0 * t3 - 3.0 * t2 + 1.0) * b + (t3 - 2.0 * t2 + t) * h * mb
        + (-2.0 * t3 + 3.0 * t2) * c + (t3 - t2) * h * mc;
}

fn mesh_inside(u: f32, v: f32) -> vec2<f32> {
    let cols = i32(p.grid.z);
    let rows = i32(p.grid.w);
    var i = 0;
    var j = 0;
    for (var k = 1; k < cols - 1; k = k + 1) {
        if (u >= mesh_kx(k)) { i = k; }
    }
    for (var k = 1; k < rows - 1; k = k + 1) {
        if (v >= mesh_ky(k)) { j = k; }
    }
    var q: array<vec2<f32>, 4>;
    for (var m = 0; m < 4; m = m + 1) {
        let r = j - 1 + m;
        q[m] = hermite(
            mesh_kx(i - 1), mesh_kx(i), mesh_kx(i + 1), mesh_kx(i + 2),
            mesh_node(i - 1, r), mesh_node(i, r), mesh_node(i + 1, r), mesh_node(i + 2, r), u);
    }
    return hermite(
        mesh_ky(j - 1), mesh_ky(j), mesh_ky(j + 1), mesh_ky(j + 2), q[0], q[1], q[2], q[3], v);
}

// Where picture position (u, v) lands on the display; past the picture's edge
// it carries on in a straight line.
fn mesh_eval(u: f32, v: f32) -> vec2<f32> {
    let uc = clamp(u, 0.0, 1.0);
    let vc = clamp(v, 0.0, 1.0);
    let e = 0.01;
    var o = mesh_inside(uc, vc);
    if (u > 1.0) {
        o = o + (u - uc) * (mesh_inside(1.0, vc) - mesh_inside(1.0 - e, vc)) / e;
    } else if (u < 0.0) {
        o = o + (u - uc) * (mesh_inside(e, vc) - mesh_inside(0.0, vc)) / e;
    }
    if (v > 1.0) {
        o = o + (v - vc) * (mesh_inside(uc, 1.0) - mesh_inside(uc, 1.0 - e)) / e;
    } else if (v < 0.0) {
        o = o + (v - vc) * (mesh_inside(uc, e) - mesh_inside(uc, 0.0)) / e;
    }
    return o;
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VOut {
    // The layer is a grid of n by n cells, two triangles each (one cell
    // without a mesh warp).
    let n = p.grid.x;
    let cell = vi / 6u;
    var tri = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0));
    let c = (vec2<f32>(f32(cell % n), f32(cell / n)) + tri[vi % 6u]) / f32(n);
    let n0 = vec2<f32>(mix(p.rect.x, p.rect.z, c.x), mix(p.rect.y, p.rect.w, c.y));
    let ndc = vec2<f32>(
        p.x0.x * n0.x + p.x0.y * n0.y + p.x0.z,
        p.x1.x * n0.x + p.x1.y * n0.y + p.x1.z);
    let cu = vec3<f32>((ndc.x + 1.0) * 0.5, (1.0 - ndc.y) * 0.5, 1.0);
    var o: VOut;
    if (p.grid.y != 0u) {
        // The mesh puts the picture on the display; the placement of the
        // display on the screen follows.
        let su = (cu.x - p.slice.x) * p.slice.z;
        let sv = (cu.y - p.slice.y) * p.slice.w;
        let dsp = vec3<f32>(mesh_eval(su, sv), 1.0);
        let q = vec3<f32>(dot(p.h0.xyz, dsp), dot(p.h1.xyz, dsp), dot(p.h2.xyz, dsp));
        o.pos = vec4<f32>(2.0 * q.x - q.z, q.z - 2.0 * q.y, 0.0, q.z);
        o.display = dsp;
    } else {
        // Projective transform; the GPU's perspective divide by w (with
        // perspective-correct interpolation) does the rest.
        let q = vec3<f32>(dot(p.h0.xyz, cu), dot(p.h1.xyz, cu), dot(p.h2.xyz, cu));
        o.pos = vec4<f32>(2.0 * q.x - q.z, q.z - 2.0 * q.y, 0.0, q.z);
        o.display = vec3<f32>(dot(p.c0.xyz, cu), dot(p.c1.xyz, cu), dot(p.c2.xyz, cu));
    }
    o.uv = mix(p.uvr.xy, p.uvr.zw, c);
    o.canvas = cu.xy;
    return o;
}

// The layer's picture at `uv`, in RGB.
fn layer_at(uv: vec2<f32>) -> vec4<f32> {
    // 0 RGBA; 3 RGBA of uploaded half floats, which may hold light past SDR
    // white (an EXR's: `media::linear`).
    if (p.mode == 0u || p.mode == 3u) {
        return textureSampleLevel(t0, s, uv, 0.0);
    }
    if (p.mode == 2u) {
        // Hap Q: scaled YCoCg in a BC3 texture (Co red, Cg green, the scale in
        // blue, Y in alpha).
        let q = textureSampleLevel(t0, s, uv, 0.0);
        let k = 1.0 / (q.b * (255.0 / 8.0) + 1.0);
        let co = (q.r - 128.0 / 255.0) * k;
        let cg = (q.g - 128.0 / 255.0) * k;
        return vec4<f32>(clamp(vec3<f32>(q.a + co - cg, q.a + cg, q.a - co - cg),
                               vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }
    let yuv = vec4<f32>(
        textureSampleLevel(t0, s, uv, 0.0).r,
        textureSampleLevel(t1, s, uv, 0.0).r,
        textureSampleLevel(t2, s, uv, 0.0).r,
        1.0);
    return vec4<f32>(clamp(vec3<f32>(dot(p.r, yuv), dot(p.g, yuv), dot(p.b, yuv)),
                           vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// The layer's colour and its alpha (opacity and key in it), not yet
// multiplied: the plain `fs` multiplies, the mix pass blends and masks first.
fn shade(in: VOut) -> vec4<f32> {
    // Layers that overhang the canvas (fill/crop) must not show outside the pinned shape.
    if (any(in.canvas < vec2<f32>(0.0)) || any(in.canvas > vec2<f32>(1.0))) {
        discard;
    }
    // A corner pin past the edge of a sub display is cut off there, as a
    // real display's edge would.
    let d = in.display.xy / in.display.z;
    if (any(d < vec2<f32>(0.0)) || any(d > vec2<f32>(1.0))) {
        discard;
    }
    let texel = p.fx1.zw;
    var uv = in.uv;
    // Pixelate: every pixel of a block looks at the block's middle.
    if (p.fx0.z >= 2.0) {
        let cell = p.fx0.z * texel;
        uv = (floor(uv / cell) + 0.5) * cell;
    }
    var rgba = layer_at(uv);
    // What a colour may reach: SDR white, or for half floats drawn for an
    // HDR display the largest half (light past white, `deep.rs`). Anywhere
    // else it is clipped here, before the fade, as an 8-bit decode is.
    let top = select(1.0, 65504.0, p.mode == 3u && p.past_white != 0u);
    // Blur: the average of samples spread over a disc, turned a different
    // way at each pixel so the pattern doesn't show (fx::blur_taps).
    if (p.fx0.x >= 0.25) {
        let n = clamp(u32(round(p.fx0.x * 0.7)), 8u, 48u);
        let turn = fract(52.9829189 * fract(dot(in.pos.xy, vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
        var acc = rgba;
        for (var i = 0u; i < n; i = i + 1u) {
            let r = sqrt((f32(i) + 0.5) / f32(n)) * p.fx0.x;
            let a = f32(i) * 2.39996323 + turn;
            acc = acc + layer_at(uv + vec2<f32>(cos(a), sin(a)) * r * texel);
        }
        rgba = acc / f32(n + 1u);
    }
    // Sharpen: push each pixel away from the average of its four neighbours.
    if (p.fx0.y >= 0.01) {
        let near = (layer_at(uv + vec2<f32>(texel.x, 0.0)) + layer_at(uv - vec2<f32>(texel.x, 0.0))
            + layer_at(uv + vec2<f32>(0.0, texel.y)) + layer_at(uv - vec2<f32>(0.0, texel.y))) * 0.25;
        rgba = vec4<f32>(clamp(rgba.rgb + p.fx0.y * (rgba.rgb - near.rgb), vec3<f32>(0.0), vec3<f32>(top)), rgba.a);
    }
    // Key out the screen colour (and pull its spill from what stays), then
    // correct the colour. This is what color::apply does, number for number.
    var rgb = rgba.rgb;
    var key_a = 1.0;
    if (p.key_on != 0u) {
        let cbcr = vec2<f32>(
            dot(rgb, vec3<f32>(-0.168736, -0.331264, 0.5)),
            dot(rgb, vec3<f32>(0.5, -0.418688, -0.081312)));
        key_a = smoothstep(p.kc.z, p.kc.z + p.kc.w, distance(cbcr, p.kc.xy));
        let m = p.ks.xyz;
        let other = max(max(rgb.r * (1.0 - m.r), rgb.g * (1.0 - m.g)), rgb.b * (1.0 - m.b));
        let dom = dot(rgb, m);
        rgb = rgb + m * (min(dom, other) - dom) * p.ks.w;
    }
    rgb = clamp(
        vec3<f32>(
            dot(p.cm0.xyz, rgb) + p.cm0.w,
            dot(p.cm1.xyz, rgb) + p.cm1.w,
            dot(p.cm2.xyz, rgb) + p.cm2.w),
        vec3<f32>(0.0), vec3<f32>(top));
    rgb = mix(rgb, vec3<f32>(1.0) - rgb, p.fx0.w);
    if (p.fx1.x > 0.0) {
        // Darker towards the corners of the picture (fx::vignette_factor).
        let c = (in.uv - p.uvr.xy) / (p.uvr.zw - p.uvr.xy);
        let r = length((c - vec2<f32>(0.5)) * 2.0) / 1.41421356;
        let soft = clamp(p.fx1.y, 0.05, 1.0);
        let t = clamp((r - (1.0 - soft)) / soft, 0.0, 1.0);
        rgb = rgb * (1.0 - p.fx1.x * t * t * (3.0 - 2.0 * t));
    }
    let a = rgba.a * key_a * p.opacity;
    return vec4<f32>(rgb, a);
}
"#
    };
}
pub(crate) use shader_head;

const SHADER: &str = concat!(
    shader_head!(),
    r#"
@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let o = shade(in);
    return vec4<f32>(o.rgb * o.a, o.a);
}
"#
);

/// Where a layer draws once its fit, crop and transform are applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerPlacement {
    /// NDC rectangle (x0, y0 top-left, x1, y1 bottom-right) after cropping.
    pub rect: [f32; 4],
    /// Rows (m00, m01, tx) and (m10, m11, ty) mapping the rect's NDC corners
    /// to their final NDC positions.
    pub xf: [[f32; 4]; 2],
    /// The part of the texture drawn: u0, v0, u1, v1.
    pub uvr: [f32; 4],
}

/// Combine a layer's fitted NDC rect with its cue's transform. Scale and
/// rotation act about the centre of the uncropped picture; rotation is done
/// in pixel proportions so it doesn't shear on a non-square canvas.
pub fn layer_placement(fitted: [f32; 4], canvas: (u32, u32), t: &LayerTransform) -> LayerPlacement {
    // Crops are limited so something always remains. A crop that isn't a
    // number is no crop: as a bound it would panic in `clamp`, on the render
    // thread.
    let sane = |v: f32| if v.is_finite() { v } else { 0.0 };
    let cl = sane(t.crop[0]).clamp(0.0, 0.99);
    let ct = sane(t.crop[1]).clamp(0.0, 0.99);
    let cr = sane(t.crop[2]).clamp(0.0, 0.99 - cl);
    let cb = sane(t.crop[3]).clamp(0.0, 0.99 - ct);
    let [x0, y0, x1, y1] = fitted;
    let (w, h) = (x1 - x0, y1 - y0);
    let rect = [x0 + w * cl, y0 + h * ct, x1 - w * cr, y1 - h * cb];
    let aspect = canvas.0.max(1) as f32 / canvas.1.max(1) as f32;
    let (s, c) = t.rotation.to_radians().sin_cos();
    let xf = [
        [c * t.scale_x, s * t.scale_y / aspect, 2.0 * t.x, 0.0],
        [-s * t.scale_x * aspect, c * t.scale_y, -2.0 * t.y, 0.0],
    ];
    LayerPlacement {
        rect,
        xf,
        uvr: [cl, ct, 1.0 - cr, 1.0 - cb],
    }
}

/// What the shader needs to draw through `mesh`: the grid settings, where its
/// columns and rows lie, and its points.
#[allow(clippy::type_complexity)]
fn mesh_uniforms(
    mesh: Option<&Mesh>,
) -> (
    [u32; 4],
    [[f32; 4]; LINE_VECS],
    [[f32; 4]; LINE_VECS],
    [[f32; 4]; MESH_VECS],
) {
    let mut mx = [[0.0; 4]; LINE_VECS];
    let mut my = [[0.0; 4]; LINE_VECS];
    let mut points = [[0.0; 4]; MESH_VECS];
    let Some(m) = mesh.filter(|m| m.is_valid()) else {
        return ([1, 0, 0, 0], mx, my, points);
    };
    for (k, v) in m.xs.iter().enumerate() {
        mx[k / 4][k % 4] = *v;
    }
    for (k, v) in m.ys.iter().enumerate() {
        my[k / 4][k % 4] = *v;
    }
    for (k, p) in m.points.iter().enumerate() {
        points[k / 2][k % 2 * 2..k % 2 * 2 + 2].copy_from_slice(p);
    }
    (
        [
            mesh_cells(m.cols().max(m.rows())),
            1,
            m.cols() as u32,
            m.rows() as u32,
        ],
        mx,
        my,
        points,
    )
}

/// A 3×3 projective transform stored as three padded rows.
pub type Homography = [[f32; 4]; 3];

pub const IDENTITY: Homography = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// The homography taking the unit square (0,0)-(1,1) to `corners` (top-left,
/// top-right, bottom-right, bottom-left), after Heckbert's square-to-quad
/// mapping. Returns the identity for degenerate corners.
pub fn corner_pin(corners: &[[f32; 2]; 4]) -> Homography {
    let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = corners.map(|c| c.map(f64::from));
    let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let den = dx1 * dy2 - dx2 * dy1;
    if den.abs() < 1e-12 {
        return IDENTITY;
    }
    let g = (dx3 * dy2 - dx2 * dy3) / den;
    let h = (dx1 * dy3 - dx3 * dy1) / den;
    let row = |a: f64, b: f64, c: f64| [a as f32, b as f32, c as f32, 0.0];
    [
        row(x1 - x0 + g * x1, x3 - x0 + h * x3, x0),
        row(y1 - y0 + g * y1, y3 - y0 + h * y3, y0),
        row(g, h, 1.0),
    ]
}

/// The homography applying `first`, then `then`.
pub fn compose(then: &Homography, first: &Homography) -> Homography {
    let mut out = [[0.0; 4]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().take(3).enumerate() {
            *v = (0..3).map(|k| then[r][k] * first[k][c]).sum();
        }
    }
    out
}

/// Apply a homography to a point.
pub fn project(h: &Homography, u: f32, v: f32) -> [f32; 2] {
    let w = h[2][0] * u + h[2][1] * v + h[2][2];
    [
        (h[0][0] * u + h[0][1] * v + h[0][2]) / w,
        (h[1][0] * u + h[1][1] * v + h[1][2]) / w,
    ]
}

/// What a device is asked for: block-compressed textures (Hap) and 16-bit
/// normalised ones (10-bit video for a 16-bit display, `deep.rs`), where the
/// card has them; neither changes how anything else is drawn.
fn features_for(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
}

/// Limited-range 10-bit YUV (each sample's 10 bits in the low bits of 16,
/// `yuv420p10le`, read as `R16Unorm`: a sample `s` is its code / 65535) →
/// full-range RGB coefficients: Y' = (code - 64) / 876, C = (code - 512) / 896.
fn yuv_rows_10(matrix: ColorMatrix) -> [[f32; 4]; 3] {
    let (rv, gu, gv, bu) = matrix_coefficients(matrix);
    let ys = 65535.0 / 876.0;
    let cs = 65535.0 / 896.0;
    let y0 = 64.0 / 876.0;
    let c0 = 512.0 / 896.0;
    let row = |ku: f32, kv: f32| [ys, ku * cs, kv * cs, -y0 - ku * c0 - kv * c0];
    [row(0.0, rv), row(gu, gv), row(bu, 0.0)]
}

/// The matrix's (R from V, G from U, G from V, B from U).
fn matrix_coefficients(matrix: ColorMatrix) -> (f32, f32, f32, f32) {
    match matrix {
        ColorMatrix::Bt601 => (1.402, -0.344_136, -0.714_136, 1.772),
        ColorMatrix::Bt709 => (1.5748, -0.187_324, -0.468_124, 1.8556),
        ColorMatrix::Bt2020 => (1.4746, -0.164_553, -0.571_353, 1.8814),
    }
}

/// Limited-range YUV → full-range RGB coefficients.
fn yuv_rows(matrix: ColorMatrix) -> [[f32; 4]; 3] {
    let (rv, gu, gv, bu) = matrix_coefficients(matrix);
    let ys = 255.0 / 219.0;
    let cs = 255.0 / 224.0;
    let y0 = 16.0 / 255.0;
    let c0 = 128.0 / 255.0;
    let row = |ku: f32, kv: f32| [ys, ku * cs, kv * cs, -ys * y0 - ku * cs * c0 - kv * cs * c0];
    [row(0.0, rv), row(gu, gv), row(bu, 0.0)]
}

pub struct Compositor {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    dummy: wgpu::TextureView,
    /// Blend modes and masks (`layer_mix`): its pipelines are made only at
    /// the first blended or masked layer.
    pub mix: crate::layer_mix::MixKit,
}

impl Compositor {
    fn new(device: &wgpu::Device) -> Compositor {
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex_entry(1),
                tex_entry(2),
                tex_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compositor"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let dummy = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("dummy"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let mix = crate::layer_mix::MixKit::new(device, &layout, &sampler, &dummy);
        Compositor {
            layout,
            pipeline_layout,
            shader,
            sampler,
            dummy,
            mix,
        }
    }

    pub fn pipeline(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        // A format something draws in: the blend and mask pipelines are
        // warmed for it when a show needs them (`MixKit::warm`).
        self.mix.note_format(format);
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("compositor"),
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

const BLEND_SHADER: &str = r#"
struct Blend {
    // Left, right, top and bottom, as fractions of the display; then gamma.
    edges: vec4<f32>,
    gamma: vec4<f32>,
};
@group(0) @binding(0) var<uniform> b: Blend;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var o: VOut;
    o.pos = vec4<f32>(p[i], 0.0, 1.0);
    o.uv = vec2<f32>((p[i].x + 1.0) * 0.5, (1.0 - p[i].y) * 0.5);
    return o;
}

// blend.rs: a smoothstep share of the light, as a signal for the projector's gamma.
fn edge(pos: f32, width: f32) -> f32 {
    if (width <= 0.0) {
        return 1.0;
    }
    let t = clamp(pos / width, 0.0, 1.0);
    return pow(t * t * (3.0 - 2.0 * t), 1.0 / max(b.gamma.x, 1.0));
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let m = edge(in.uv.x, b.edges.x) * edge(1.0 - in.uv.x, b.edges.y)
        * edge(in.uv.y, b.edges.z) * edge(1.0 - in.uv.y, b.edges.w);
    return vec4<f32>(m, m, m, 1.0);
}
"#;

/// vec4s of a blend map's shares in the map fade's uniform
/// (`blend::MAP_MOST` / 4).
const MAP_VECS: usize = crate::blend::MAP_MOST / 4;

/// The fade with a blend map (`blend::BlendMap`): the edges' fade times the
/// map's share, bilinear in light between its points, as a signal for the
/// projector's gamma. Its own module, so the edges' fade is exactly as it was;
/// drawn only while the display's blend has a map.
const MAP_BLEND_SHADER: &str = r#"
struct Blend {
    // Left, right, top and bottom, as fractions of the display; then gamma.
    edges: vec4<f32>,
    gamma: vec4<f32>,
    // The map's columns and rows.
    size: vec4<f32>,
    shares: array<vec4<f32>, 960>,
};
@group(0) @binding(0) var<uniform> b: Blend;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var o: VOut;
    o.pos = vec4<f32>(p[i], 0.0, 1.0);
    o.uv = vec2<f32>((p[i].x + 1.0) * 0.5, (1.0 - p[i].y) * 0.5);
    return o;
}

fn edge(pos: f32, width: f32) -> f32 {
    if (width <= 0.0) {
        return 1.0;
    }
    let t = clamp(pos / width, 0.0, 1.0);
    return pow(t * t * (3.0 - 2.0 * t), 1.0 / max(b.gamma.x, 1.0));
}

fn share(k: u32) -> f32 {
    return b.shares[k / 4u][k % 4u];
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let m = edge(in.uv.x, b.edges.x) * edge(1.0 - in.uv.x, b.edges.y)
        * edge(in.uv.y, b.edges.z) * edge(1.0 - in.uv.y, b.edges.w);
    let cols = u32(b.size.x);
    let rows = u32(b.size.y);
    let fx = clamp(in.uv.x, 0.0, 1.0) * f32(cols - 1u);
    let fy = clamp(in.uv.y, 0.0, 1.0) * f32(rows - 1u);
    let i = min(u32(floor(fx)), cols - 2u);
    let j = min(u32(floor(fy)), rows - 2u);
    let tx = fx - f32(i);
    let ty = fy - f32(j);
    let top = mix(share(j * cols + i), share(j * cols + i + 1u), tx);
    let bottom = mix(share((j + 1u) * cols + i), share((j + 1u) * cols + i + 1u), tx);
    let s = max(mix(top, bottom, ty), 0.0);
    let k = m * pow(s, 1.0 / max(b.gamma.x, 1.0));
    return vec4<f32>(k, k, k, 1.0);
}
"#;

/// The black-level lift (`blend.rs`): a pass that reads the composited,
/// faded picture (drawn into `BlendPass`'s own texture) and writes it to the
/// target, outside every faded edge lifted in light:
/// `(l + (1 - l) s^gamma)^(1/gamma)`, inside one as it is (byte for byte
/// what the fade drew). Uses the fade's uniform (`gamma.y` is `l`). Its own
/// module, so the fade's shader is exactly as it was; drawn only while the
/// blend lifts.
const LIFT_SHADER: &str = r#"
struct Blend {
    edges: vec4<f32>,
    // (gamma, the lift's light l, -, -).
    gamma: vec4<f32>,
};
@group(0) @binding(0) var<uniform> b: Blend;
@group(0) @binding(1) var picture: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var o: VOut;
    o.pos = vec4<f32>(p[i], 0.0, 1.0);
    o.uv = vec2<f32>((p[i].x + 1.0) * 0.5, (1.0 - p[i].y) * 0.5);
    return o;
}

// blend.rs `lift`: inside a faded edge, nothing.
fn inside(pos: f32, width: f32) -> bool {
    return width > 0.0 && pos < width;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // (Faded already; outside every fade the fade is 1.)
    let s = textureLoad(picture, vec2<i32>(floor(in.pos.xy)), 0);
    var c = s.rgb;
    if (!(inside(in.uv.x, b.edges.x) || inside(1.0 - in.uv.x, b.edges.y)
        || inside(in.uv.y, b.edges.z) || inside(1.0 - in.uv.y, b.edges.w))) {
        let g = max(b.gamma.x, 1.0);
        let l = b.gamma.y;
        c = pow(vec3<f32>(l) + (1.0 - l) * pow(max(c, vec3<f32>(0.0)), vec3<f32>(g)),
            vec3<f32>(1.0 / g));
    }
    return vec4<f32>(c, s.a);
}
"#;

/// The fade with a brightness and colour match (`blend::LightMatch`): the
/// edges' fade times (the grid's share, the blend map's times the match's
/// gain, bilinear in light, × the channel's gain) as a signal for the
/// projector's gamma, per channel. One draw, multiplied in as the fade is
/// (`blend::mask_rgb` is its reference). Its own module, so the edges' and
/// the map's fades are exactly as they were; drawn only while the display's
/// blend has a match.
const LIGHT_SHADER: &str = r#"
struct Blend {
    // Left, right, top and bottom, as fractions of the display; then gamma.
    edges: vec4<f32>,
    gamma: vec4<f32>,
    // The grid's columns and rows.
    size: vec4<f32>,
    // The channel gains (red, green, blue), in light.
    channels: vec4<f32>,
    shares: array<vec4<f32>, 960>,
};
@group(0) @binding(0) var<uniform> b: Blend;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var o: VOut;
    o.pos = vec4<f32>(p[i], 0.0, 1.0);
    o.uv = vec2<f32>((p[i].x + 1.0) * 0.5, (1.0 - p[i].y) * 0.5);
    return o;
}

fn edge(pos: f32, width: f32) -> f32 {
    if (width <= 0.0) {
        return 1.0;
    }
    let t = clamp(pos / width, 0.0, 1.0);
    return pow(t * t * (3.0 - 2.0 * t), 1.0 / max(b.gamma.x, 1.0));
}

fn share(k: u32) -> f32 {
    return b.shares[k / 4u][k % 4u];
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let m = edge(in.uv.x, b.edges.x) * edge(1.0 - in.uv.x, b.edges.y)
        * edge(in.uv.y, b.edges.z) * edge(1.0 - in.uv.y, b.edges.w);
    let cols = u32(b.size.x);
    let rows = u32(b.size.y);
    let fx = clamp(in.uv.x, 0.0, 1.0) * f32(cols - 1u);
    let fy = clamp(in.uv.y, 0.0, 1.0) * f32(rows - 1u);
    let i = min(u32(floor(fx)), cols - 2u);
    let j = min(u32(floor(fy)), rows - 2u);
    let tx = fx - f32(i);
    let ty = fy - f32(j);
    let top = mix(share(j * cols + i), share(j * cols + i + 1u), tx);
    let bottom = mix(share((j + 1u) * cols + i), share((j + 1u) * cols + i + 1u), tx);
    let s = max(mix(top, bottom, ty), 0.0);
    let k = m * pow(s * max(b.channels.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / max(b.gamma.x, 1.0)));
    return vec4<f32>(k, 1.0);
}
"#;

/// The colour pass (a brightness and colour match's 3 × 3, `blend.rs`
/// `drawn_rgb`): reads the composited, faded picture and writes it to the
/// target through the matrix in light, `(M s^gamma)^(1/gamma)` (below 0 is
/// 0; nothing is clipped at white, for a picture past it), then the
/// black-level lift as the lift pass does when the blend lifts. Its own
/// module and uniform, drawn only while the match has a matrix.
const COLOUR_SHADER: &str = r#"
struct Colour {
    edges: vec4<f32>,
    // (gamma, the lift's light l, -, -).
    gamma: vec4<f32>,
    // The matrix's rows (out red, green, blue).
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
};
@group(0) @binding(0) var<uniform> c: Colour;
@group(0) @binding(1) var picture: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    var o: VOut;
    o.pos = vec4<f32>(p[i], 0.0, 1.0);
    o.uv = vec2<f32>((p[i].x + 1.0) * 0.5, (1.0 - p[i].y) * 0.5);
    return o;
}

fn inside(pos: f32, width: f32) -> bool {
    return width > 0.0 && pos < width;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    let s = textureLoad(picture, vec2<i32>(floor(in.pos.xy)), 0);
    let g = max(c.gamma.x, 1.0);
    let lin = pow(max(s.rgb, vec3<f32>(0.0)), vec3<f32>(g));
    let out = vec3<f32>(dot(c.r.xyz, lin), dot(c.g.xyz, lin), dot(c.b.xyz, lin));
    var v = pow(max(out, vec3<f32>(0.0)), vec3<f32>(1.0 / g));
    let l = c.gamma.y;
    if (l > 0.0 && !(inside(in.uv.x, c.edges.x) || inside(1.0 - in.uv.x, c.edges.y)
        || inside(in.uv.y, c.edges.z) || inside(1.0 - in.uv.y, c.edges.w))) {
        v = pow(vec3<f32>(l) + (1.0 - l) * pow(v, vec3<f32>(g)), vec3<f32>(1.0 / g));
    }
    return vec4<f32>(v, s.a);
}
"#;

/// The texture a lifted window's picture is composited into before the
/// lift pass reads it, at the target's size.
struct LiftScratch {
    size: (u32, u32),
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// The colour pass's bind group for it, made at its first matrix.
    colour: std::sync::OnceLock<wgpu::BindGroup>,
}

/// A brightness and colour match's fade (`LIGHT_SHADER`): made at the first
/// match drawn.
pub struct LightKit {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// The colour pass (`COLOUR_SHADER`): made at the first matrix drawn.
pub struct ColourKit {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
}

/// The fade at the edges of a window's picture: a pass drawn last that
/// multiplies what is there by the fade (see `blend.rs`). With a black-level
/// lift the picture is composited and faded into a texture of its own and the lift
/// pass draws it to the target lifted (it must read the picture);
/// without one nothing of the lift is made or recorded.
pub struct BlendPass {
    pipeline: wgpu::RenderPipeline,
    /// The lift's pass (drawn only while `lifting`).
    lift: wgpu::RenderPipeline,
    lift_layout: wgpu::BindGroupLayout,
    lifting: std::sync::atomic::AtomicBool,
    format: wgpu::TextureFormat,
    /// Made at the first lifted picture, again only at a new size.
    scratch: std::sync::Mutex<Option<Arc<LiftScratch>>>,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// The fade with a blend map (drawn only while `mapping`): made at the
    /// first map (`map_kit`), so a show without one compiles no new shader
    /// and records exactly the commands of before.
    map: std::sync::OnceLock<MapKit>,
    mapping: std::sync::atomic::AtomicBool,
    /// The fade with a brightness and colour match (drawn only while
    /// `lighting`), and its colour pass (only while `colouring`, after the
    /// composite as the lift is): each made at its first use, so a show
    /// without one compiles nothing new and records the commands of before.
    light: std::sync::OnceLock<LightKit>,
    lighting: std::sync::atomic::AtomicBool,
    colour: std::sync::OnceLock<ColourKit>,
    colouring: std::sync::atomic::AtomicBool,
    /// What the map's kit is made with.
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
}

/// A full-screen pass's pipeline: `source`'s `vs` and `fs`, into `format`,
/// blended by `blend`.
fn full_screen_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    label: &str,
    source: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The blend map's pipeline, uniform and bind group (`BlendPass::map`).
pub struct MapKit {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// What the fade multiplies with: what is there times the fade (colour),
/// and what was there (alpha).
const MULTIPLY: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::Src,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

impl BlendPass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> BlendPass {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blend"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blend"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blend"),
            source: wgpu::ShaderSource::Wgsl(BLEND_SHADER.into()),
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blend"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blend"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blend"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(MULTIPLY),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // The lift pass: the fade's uniform and the picture it reads.
        let lift_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("black-level lift"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let lift_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("black-level lift"),
            bind_group_layouts: &[Some(&lift_layout)],
            immediate_size: 0,
        });
        let lift_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("black-level lift"),
            source: wgpu::ShaderSource::Wgsl(LIFT_SHADER.into()),
        });
        let lift = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("black-level lift"),
            layout: Some(&lift_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &lift_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &lift_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        BlendPass {
            pipeline,
            lift,
            lift_layout,
            lifting: std::sync::atomic::AtomicBool::new(false),
            format,
            scratch: std::sync::Mutex::new(None),
            buffer,
            bind_group,
            map: std::sync::OnceLock::new(),
            mapping: std::sync::atomic::AtomicBool::new(false),
            light: std::sync::OnceLock::new(),
            lighting: std::sync::atomic::AtomicBool::new(false),
            colour: std::sync::OnceLock::new(),
            colouring: std::sync::atomic::AtomicBool::new(false),
            device: device.clone(),
            layout,
            pipeline_layout,
        }
    }

    /// The blend map's kit, made the first time a map is drawn.
    fn map_kit(&self) -> &MapKit {
        self.map.get_or_init(|| {
            let device = &self.device;
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("blend map"),
                source: wgpu::ShaderSource::Wgsl(MAP_BLEND_SHADER.into()),
            });
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("blend map"),
                size: (48 + MAP_VECS * 16) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blend map"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("blend map"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.format,
                        blend: Some(MULTIPLY),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
            MapKit {
                pipeline,
                buffer,
                bind_group,
            }
        })
    }

    /// Whether its blend map's kit has been made (tests).
    #[cfg(test)]
    pub fn made_map_kit(&self) -> bool {
        self.map.get().is_some()
    }

    /// The light match's fade, made the first time a match is drawn.
    fn light_kit(&self) -> &LightKit {
        self.light.get_or_init(|| {
            let device = &self.device;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("light match"),
                size: (64 + MAP_VECS * 16) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("light match"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            let pipeline = full_screen_pipeline(
                device,
                &self.pipeline_layout,
                "light match",
                LIGHT_SHADER,
                self.format,
                Some(MULTIPLY),
            );
            LightKit {
                pipeline,
                buffer,
                bind_group,
            }
        })
    }

    /// The colour pass's kit, made the first time a matrix is drawn.
    fn colour_kit(&self) -> &ColourKit {
        self.colour.get_or_init(|| {
            let device = &self.device;
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("colour match"),
                bind_group_layouts: &[Some(&self.lift_layout)],
                immediate_size: 0,
            });
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("colour match"),
                size: 80,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let pipeline = full_screen_pipeline(
                device,
                &layout,
                "colour match",
                COLOUR_SHADER,
                self.format,
                None,
            );
            ColourKit { pipeline, buffer }
        })
    }

    /// Whether its light match's kits have been made (tests): the fade's,
    /// the colour pass's.
    #[cfg(test)]
    pub fn made_light_kits(&self) -> (bool, bool) {
        (self.light.get().is_some(), self.colour.get().is_some())
    }

    /// Set the fade to draw (and its black-level lift, if it has one: see
    /// `EdgeBlend::lifts`).
    pub fn set(&self, queue: &wgpu::Queue, blend: &EdgeBlend) {
        let b = blend.clamped();
        let lifts = blend.lifts();
        // The lift's light outside the fades (0, as 0.29 wrote, with none).
        let l = if lifts {
            crate::blend::lift_light(b.black)
        } else {
            0.0
        };
        let data = [b.left, b.right, b.top, b.bottom, b.gamma, l, 0.0, 0.0];
        // A brightness and colour match that changes something: its fade
        // (and its matrix's pass); without one, as before.
        let light = b.light.as_deref().filter(|_| b.has_light());
        let matrix = light.and_then(|m| m.matrix());
        if let Some(m) = matrix {
            let row = |k: usize| [m[k * 3], m[k * 3 + 1], m[k * 3 + 2], 0.0];
            let mut all = data.to_vec();
            for k in 0..3 {
                all.extend_from_slice(&row(k));
            }
            queue.write_buffer(&self.colour_kit().buffer, 0, bytemuck::cast_slice(&all));
        }
        self.colouring
            .store(matrix.is_some(), std::sync::atomic::Ordering::Relaxed);
        self.lighting
            .store(light.is_some(), std::sync::atomic::Ordering::Relaxed);
        match (light, &b.map) {
            (Some(light), _) => {
                let (cols, rows, values) =
                    crate::blend::fade_grid(&b).unwrap_or((2, 2, vec![1.0; 4]));
                let ch = light.channels();
                let mut all = Vec::with_capacity(16 + cols * rows);
                all.extend_from_slice(&data);
                all.extend_from_slice(&[cols as f32, rows as f32, 0.0, 0.0]);
                all.extend_from_slice(&[ch[0], ch[1], ch[2], 1.0]);
                all.extend(values);
                all.resize(all.len().div_ceil(4) * 4, 0.0);
                queue.write_buffer(&self.light_kit().buffer, 0, bytemuck::cast_slice(&all));
                // The lift pass reads the edges and its light from the plain
                // fade's uniform.
                if lifts {
                    queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&data));
                }
            }
            // With a blend map, its own uniform (the edges' as above, then the
            // map); without one, exactly the bytes and commands of before.
            (None, Some(map)) => {
                let mut all = Vec::with_capacity(12 + map.cols() * map.rows());
                all.extend_from_slice(&data);
                all.extend_from_slice(&[map.cols() as f32, map.rows() as f32, 0.0, 0.0]);
                all.extend(map.values());
                // Whole vec4s.
                all.resize(all.len().div_ceil(4) * 4, 0.0);
                queue.write_buffer(&self.map_kit().buffer, 0, bytemuck::cast_slice(&all));
            }
            (None, None) => queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&data)),
        }
        self.mapping.store(
            b.map.is_some() && light.is_none(),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.lifting
            .store(lifts, std::sync::atomic::Ordering::Relaxed);
    }

    fn lifting(&self) -> bool {
        self.lifting.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the colour pass follows the composite (a match's matrix).
    fn colouring(&self) -> bool {
        self.colouring.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Record the pass that reads the composited picture (`scratch`) and
    /// draws it on the target: the colour pass with a matrix (which lifts
    /// too, when the blend does), else the lift.
    fn record_after(&self, pass: &mut wgpu::RenderPass<'_>, scratch: &LiftScratch) {
        match self.colour.get().filter(|_| self.colouring()) {
            Some(kit) => {
                let group = scratch.colour.get_or_init(|| {
                    self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("colour match"),
                        layout: &self.lift_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: kit.buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&scratch.view),
                            },
                        ],
                    })
                });
                pass.set_pipeline(&kit.pipeline);
                pass.set_bind_group(0, group, &[]);
            }
            None => {
                pass.set_pipeline(&self.lift);
                pass.set_bind_group(0, &scratch.bind_group, &[]);
            }
        }
        pass.draw(0..3, 0..1);
    }

    /// Record the fade into `pass` (with a lift, the lift pass follows: see
    /// `composite`).
    fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(kit) = self
            .light
            .get()
            .filter(|_| self.lighting.load(std::sync::atomic::Ordering::Relaxed))
        {
            pass.set_pipeline(&kit.pipeline);
            pass.set_bind_group(0, &kit.bind_group, &[]);
        } else if let Some(kit) = self
            .map
            .get()
            .filter(|_| self.mapping.load(std::sync::atomic::Ordering::Relaxed))
        {
            pass.set_pipeline(&kit.pipeline);
            pass.set_bind_group(0, &kit.bind_group, &[]);
        } else {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
        }
        pass.draw(0..3, 0..1);
    }

    /// The texture a lifted picture of `size` is composited into (kept;
    /// made again at a new size).
    fn scratch(&self, device: &wgpu::Device, size: (u32, u32)) -> Arc<LiftScratch> {
        let mut kept = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = kept.as_ref().filter(|s| s.size == size) {
            return s.clone();
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("black-level lift picture"),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("black-level lift"),
            layout: &self.lift_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        let s = Arc::new(LiftScratch {
            size,
            view,
            bind_group,
            colour: std::sync::OnceLock::new(),
        });
        *kept = Some(s.clone());
        s
    }
}

enum Planes {
    Yuv([wgpu::Texture; 3]),
    Rgba(wgpu::Texture),
    /// A block-compressed texture, as a Hap frame holds one.
    Bc(wgpu::Texture, HapFormat),
}

/// Who is drawing a layer. An output window and its previews in the main
/// window draw the same layer at different sizes and warps from different
/// threads, so each gets its own uniform buffer (placement) and bind group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The output's own preview.
    Preview,
    /// The preview of a whole physical display, with its sub displays.
    Screen,
    /// A fullscreen output window (by the number of its display). Windows
    /// that show the same picture, as projectors sharing a wide one do,
    /// must not share a slot.
    Window(u8),
    /// A stream being sent out (by the number of the stream).
    Capture(u8),
    /// One tile of the Preview pane's multiview (by its place in the grid): the tiles are
    /// drawn in the same frame at different sizes, so each needs its own.
    Multi(u8),
    /// A display's picture drawn for the 3D stage (`stage_render`), one display
    /// after another on its thread, each submitted before the next is set.
    Stage,
    /// Every other preview's: by its host (a Preview pane's instance past the
    /// first, the Operator view, the timeline workspace's monitor: see
    /// `dock::OPERATOR_PREVIEW`) and its place there (0 its single picture,
    /// 1 + n its multiview tile n). Several previews may draw at once, in the
    /// main window and in windows of their own, so none shares another's.
    /// Made only when first drawn (`LayerTexture::extra`). Made with
    /// `Slot::single` and `Slot::tile`.
    View(u8, u8),
    /// A canvas drawn for a mapped picture (`mapped::Drawer`): by its owner
    /// (`mapped::MapOwner::number`: a window, a stream, the stage's throws)
    /// and its place there (frame and feed). A layer may be on two canvases,
    /// and two windows may show one canvas, so none shares another's. Made
    /// only when first drawn, as `View`s are.
    Map(u8, u8),
}

/// How many windows can draw the same layer at once without sharing a slot.
const WINDOW_SLOTS: usize = 8;
/// And how many streams.
pub const CAPTURE_SLOTS: usize = 2;
/// And how many tiles of the multiview (it shows no more than this).
pub const MULTI_SLOTS: usize = 16;
/// The slots every layer has from the start (the first preview's among them,
/// and the 3D stage's, `Slot::Stage`).
const SLOTS: usize = 2 + WINDOW_SLOTS + CAPTURE_SLOTS + MULTI_SLOTS + 1;
/// The places a preview host has: its single picture and its tiles.
const VIEW_PLACES: usize = 1 + MULTI_SLOTS;
/// Where the `Slot::Map`s start: past every `Slot::View` a `u8` host can name.
const MAP_SLOTS_FROM: usize = SLOTS + 256 * VIEW_PLACES;
/// How many owners of mapped pictures there can be (`mapped::MapOwner`).
pub const MAP_OWNERS: usize = 32;
/// And how many canvases each draws at once (frames times feeds).
pub const MAP_PLACES: usize = crate::mapped::MAX_FRAMES * crate::mapped::MAX_FEEDS;

impl Slot {
    pub(crate) fn index(self) -> usize {
        match self {
            Slot::Preview => 0,
            Slot::Screen => 1,
            Slot::Window(n) => 2 + n as usize % WINDOW_SLOTS,
            Slot::Capture(n) => 2 + WINDOW_SLOTS + n as usize % CAPTURE_SLOTS,
            Slot::Multi(n) => 2 + WINDOW_SLOTS + CAPTURE_SLOTS + n as usize % MULTI_SLOTS,
            Slot::Stage => 2 + WINDOW_SLOTS + CAPTURE_SLOTS + MULTI_SLOTS,
            Slot::View(host, place) => {
                SLOTS + host as usize * VIEW_PLACES + (place as usize).min(VIEW_PLACES - 1)
            }
            Slot::Map(owner, place) => {
                MAP_SLOTS_FROM
                    + owner as usize % MAP_OWNERS * MAP_PLACES
                    + (place as usize).min(MAP_PLACES - 1)
            }
        }
    }

    /// Preview host `host`'s single picture (the first pane's is `Preview`).
    pub fn single(host: u8) -> Slot {
        match host {
            0 => Slot::Preview,
            h => Slot::View(h, 0),
        }
    }

    /// Tile `n` (under `MULTI_SLOTS`) of preview host `host`'s multiview (the
    /// first pane's are `Multi`).
    pub fn tile(host: u8, n: u8) -> Slot {
        let n = n.min(MULTI_SLOTS as u8 - 1);
        match host {
            0 => Slot::Multi(n),
            h => Slot::View(h, 1 + n),
        }
    }
}

/// A slot made when first drawn (`Slot::View`).
struct ExtraSlot {
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    cells: AtomicU32,
}

/// What a layer needs to make a slot later.
struct SlotMaker {
    device: wgpu::Device,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    views: [wgpu::TextureView; 3],
}

impl SlotMaker {
    fn make(&self) -> (wgpu::Buffer, wgpu::BindGroup) {
        let uniform = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("layer uniform"),
            size: std::mem::size_of::<LayerUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("layer"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        (uniform, bind_group)
    }
}

/// GPU textures for one playing layer, plus per-[`Slot`] uniforms.
pub struct LayerTexture {
    planes: Planes,
    pub width: u32,
    pub height: u32,
    matrix: ColorMatrix,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// How many cells per side each slot was last set to draw.
    cells: Vec<AtomicU32>,
    /// The `Slot::View`s, by index, made when first drawn: as many previews
    /// as there are, each with its own.
    extra: std::sync::Mutex<std::collections::HashMap<usize, ExtraSlot>>,
    maker: SlotMaker,
    /// A picture has been written into it (see `upload::Uploader`): until
    /// then it holds nothing worth showing (a YUV texture of zeros is green).
    filled: std::sync::atomic::AtomicBool,
    /// Its uploads are 16 bits a sample (`new_yuv_deep`, `new_rgba_deep`):
    /// 10-bit video for a 16-bit display (`deep.rs`). (A 16-bit target,
    /// `new_target_deep`, is told by its format: `is_deep_target`.)
    wide: bool,
    /// Its planes as a mask picture (`layer_mix`, group 1): made when it
    /// first masks a layer (a mask file's picture, a track matte).
    mask: std::sync::OnceLock<wgpu::BindGroup>,
    /// When a picture was last written into it, by `WRITES` (0: never). An
    /// output window compares what it draws with what it drew last by these
    /// (`render::Shot`): a stamp from one counter for every texture, so a
    /// new texture never reads as an old one's same picture.
    stamp: std::sync::atomic::AtomicU64,
}

/// Every picture written into any layer texture, counted: `LayerTexture::stamp`.
static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn plane(device: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    plane_for(device, w, h, format, wgpu::TextureUsages::empty())
}

fn plane_for(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    more: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("plane"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | more,
        view_formats: &[],
    })
}

fn write_plane(queue: &wgpu::Queue, tex: &wgpu::Texture, data: &[u8], bytes_per_pixel: u32) {
    let size = tex.size();
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * bytes_per_pixel),
            rows_per_image: Some(size.height),
        },
        size,
    );
}

impl LayerTexture {
    pub fn new_yuv(gpu: &Gpu, w: u32, h: u32, matrix: ColorMatrix) -> LayerTexture {
        let d = &gpu.device;
        let planes = [
            plane(d, w, h, wgpu::TextureFormat::R8Unorm),
            plane(d, w / 2, h / 2, wgpu::TextureFormat::R8Unorm),
            plane(d, w / 2, h / 2, wgpu::TextureFormat::R8Unorm),
        ];
        let views: Vec<_> = planes
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        Self::finish(
            gpu,
            Planes::Yuv(planes),
            [&views[0], &views[1], &views[2]],
            w,
            h,
            matrix,
        )
    }

    /// For 10-bit video (`yuv420p10le`, two bytes a sample) at a 16-bit
    /// display (`deep.rs`). Needs a device that reads 16-bit textures
    /// (`Gpu::reads_deep`).
    pub fn new_yuv_deep(gpu: &Gpu, w: u32, h: u32, matrix: ColorMatrix) -> LayerTexture {
        let d = &gpu.device;
        let planes = [
            plane(d, w, h, wgpu::TextureFormat::R16Unorm),
            plane(d, w / 2, h / 2, wgpu::TextureFormat::R16Unorm),
            plane(d, w / 2, h / 2, wgpu::TextureFormat::R16Unorm),
        ];
        let views: Vec<_> = planes
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        LayerTexture {
            wide: true,
            ..Self::finish(
                gpu,
                Planes::Yuv(planes),
                [&views[0], &views[1], &views[2]],
                w,
                h,
                matrix,
            )
        }
    }

    /// For a picture with transparency of more than 8 bits (`rgba64le`, two
    /// bytes a channel) at a 16-bit display. Needs `Gpu::reads_deep`.
    pub fn new_rgba_deep(gpu: &Gpu, w: u32, h: u32) -> LayerTexture {
        let tex = plane(&gpu.device, w, h, wgpu::TextureFormat::Rgba16Unorm);
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        LayerTexture {
            wide: true,
            ..Self::finish(
                gpu,
                Planes::Rgba(tex),
                [&view, dummy, dummy],
                w,
                h,
                ColorMatrix::Bt709,
            )
        }
    }

    /// For an EXR's light at a 16-bit display (`media::linear`): RGBA half
    /// floats (`Rgba16Float`), sRGB-encoded, past 1 above SDR white. (Half
    /// floats are core: no 16-bit feature is needed, but the app shows them
    /// only where `Gpu::reads_deep`, as the other 16-bit pictures.)
    pub fn new_rgba_float(gpu: &Gpu, w: u32, h: u32) -> LayerTexture {
        let tex = plane(&gpu.device, w, h, wgpu::TextureFormat::Rgba16Float);
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        LayerTexture {
            wide: true,
            ..Self::finish(
                gpu,
                Planes::Rgba(tex),
                [&view, dummy, dummy],
                w,
                h,
                ColorMatrix::Bt709,
            )
        }
    }

    /// Its uploads are 16 bits a sample (`new_yuv_deep`, `new_rgba_deep`,
    /// `new_rgba_float`).
    pub fn is_wide(&self) -> bool {
        self.wide
    }

    /// Made by `new_rgba_float`: uploaded half floats.
    pub fn is_float(&self) -> bool {
        matches!(&self.planes, Planes::Rgba(t)
            if t.format() == wgpu::TextureFormat::Rgba16Float
                && !t.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT))
    }

    /// A target drawn in the 16-bit format (`new_target_deep`).
    pub fn is_deep_target(&self) -> bool {
        self.target_format() == Some(crate::deep::DEEP)
    }

    pub fn new_rgba(gpu: &Gpu, w: u32, h: u32) -> LayerTexture {
        let tex = plane(&gpu.device, w, h, wgpu::TextureFormat::Rgba8Unorm);
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        Self::finish(
            gpu,
            Planes::Rgba(tex),
            [&view, dummy, dummy],
            w,
            h,
            ColorMatrix::Bt709,
        )
    }

    /// A plain RGBA layer that is drawn into rather than uploaded to: the 3D
    /// stage's picture (`stage_render`), placed on a display like any other.
    /// It counts as filled once `mark_drawn` says a picture is in it.
    pub fn new_target(gpu: &Gpu, w: u32, h: u32) -> LayerTexture {
        let tex = plane_for(
            &gpu.device,
            w.max(1),
            h.max(1),
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        Self::finish(
            gpu,
            Planes::Rgba(tex),
            [&view, dummy, dummy],
            w.max(1),
            h.max(1),
            ColorMatrix::Bt709,
        )
    }

    /// `new_target` in the 16-bit format (`deep::DEEP`): a mapped or MPCDI
    /// display's picture, or a 3D view a display shows, for a 16-bit display.
    pub fn new_target_deep(gpu: &Gpu, w: u32, h: u32) -> LayerTexture {
        let tex = plane_for(
            &gpu.device,
            w.max(1),
            h.max(1),
            crate::deep::DEEP,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        Self::finish(
            gpu,
            Planes::Rgba(tex),
            [&view, dummy, dummy],
            w.max(1),
            h.max(1),
            ColorMatrix::Bt709,
        )
    }

    /// The format a target (`new_target`, `new_target_deep`) is drawn in.
    pub fn target_format(&self) -> Option<wgpu::TextureFormat> {
        match &self.planes {
            Planes::Rgba(t) if t.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT) => {
                Some(t.format())
            }
            _ => None,
        }
    }

    /// A view to draw into, for a layer made by `new_target`.
    pub fn render_view(&self) -> Option<wgpu::TextureView> {
        match &self.planes {
            Planes::Rgba(t) if t.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT) => {
                Some(t.create_view(&Default::default()))
            }
            _ => None,
        }
    }

    /// Made by `new_target`: drawn into, not uploaded to.
    pub fn is_target(&self) -> bool {
        matches!(&self.planes, Planes::Rgba(t)
            if t.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT))
    }

    /// A picture has been drawn into it (`new_target`).
    pub fn mark_drawn(&self) {
        self.mark_filled();
    }

    /// A texture for Hap frames of `format`, `w` by `h` (both a multiple of 4).
    /// Needs a device that reads block-compressed textures (see `Gpu::new`).
    pub fn new_bc(gpu: &Gpu, w: u32, h: u32, format: HapFormat) -> LayerTexture {
        let bc = match format {
            HapFormat::Dxt1 => wgpu::TextureFormat::Bc1RgbaUnorm,
            HapFormat::Dxt5 | HapFormat::Dxt5YCoCg => wgpu::TextureFormat::Bc3RgbaUnorm,
        };
        let tex = plane(&gpu.device, w, h, bc);
        let view = tex.create_view(&Default::default());
        let dummy = &gpu.compositor.dummy;
        Self::finish(
            gpu,
            Planes::Bc(tex, format),
            [&view, dummy, dummy],
            w,
            h,
            ColorMatrix::Bt709,
        )
    }

    /// Whether this is a texture for Hap frames of `format`.
    pub fn is_bc(&self, format: HapFormat) -> bool {
        matches!(&self.planes, Planes::Bc(_, f) if *f == format)
    }

    /// Whether this is a texture for Hap frames of any format.
    pub fn is_bc_any(&self) -> bool {
        matches!(self.planes, Planes::Bc(..))
    }

    /// Whether this holds a plain RGBA picture.
    pub fn is_rgba(&self) -> bool {
        matches!(self.planes, Planes::Rgba(_))
    }

    /// Upload a Hap frame's texture data (its blocks, row by row).
    pub fn upload_bc(&self, queue: &wgpu::Queue, data: &[u8]) {
        let Planes::Bc(t, format) = &self.planes else {
            return;
        };
        let (bw, bh) = (self.width / 4, self.height / 4);
        if data.len() < format.texture_len(self.width, self.height) {
            return;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: t,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bw * format.block_bytes() as u32),
                rows_per_image: Some(bh),
            },
            t.size(),
        );
        self.mark_filled();
    }

    fn finish(
        gpu: &Gpu,
        planes: Planes,
        views: [&wgpu::TextureView; 3],
        width: u32,
        height: u32,
        matrix: ColorMatrix,
    ) -> LayerTexture {
        let c = &gpu.compositor;
        let maker = SlotMaker {
            device: gpu.device.clone(),
            layout: c.layout.clone(),
            sampler: c.sampler.clone(),
            views: views.map(|v| v.clone()),
        };
        LayerTexture {
            planes,
            width,
            height,
            matrix,
            slots: (0..SLOTS).map(|_| maker.make()).collect(),
            cells: (0..SLOTS).map(|_| AtomicU32::new(1)).collect(),
            extra: std::sync::Mutex::new(std::collections::HashMap::new()),
            maker,
            filled: std::sync::atomic::AtomicBool::new(false),
            stamp: std::sync::atomic::AtomicU64::new(0),
            wide: false,
            mask: std::sync::OnceLock::new(),
        }
    }

    /// How the compositor's shader reads it (`layer_at`'s mode).
    pub(crate) fn sample_mode(&self) -> u32 {
        match &self.planes {
            Planes::Yuv(_) => 1,
            Planes::Bc(_, HapFormat::Dxt5YCoCg) => 2,
            // An uploaded half-float picture (an EXR's), not a 16-bit
            // target drawn into (those hold no light past white).
            Planes::Rgba(_) if self.is_float() => 3,
            _ => 0,
        }
    }

    /// Its YUV to RGB rows (a film's; unused for RGBA).
    pub(crate) fn rows(&self) -> [[f32; 4]; 3] {
        if self.wide {
            yuv_rows_10(self.matrix)
        } else {
            yuv_rows(self.matrix)
        }
    }

    /// Its planes as a mask picture's bind group (`layer_mix`), made once.
    pub(crate) fn mask_group(&self, layout: &wgpu::BindGroupLayout) -> &wgpu::BindGroup {
        self.mask.get_or_init(|| {
            let v = &self.maker.views;
            crate::layer_mix::mask_group(
                &self.maker.device,
                layout,
                &self.maker.sampler,
                [&v[0], &v[1], &v[2]],
            )
        })
    }

    /// Run `f` on `slot`'s uniform buffer, bind group and cell count, making
    /// a `Slot::View` the first time it is drawn.
    fn with_slot<R>(
        &self,
        slot: Slot,
        f: impl FnOnce(&wgpu::Buffer, &wgpu::BindGroup, &AtomicU32) -> R,
    ) -> R {
        let i = slot.index();
        if let (Some((u, g)), Some(c)) = (self.slots.get(i), self.cells.get(i)) {
            return f(u, g, c);
        }
        let mut extra = self.extra.lock().unwrap_or_else(|p| p.into_inner());
        let e = extra.entry(i).or_insert_with(|| {
            let (uniform, group) = self.maker.make();
            ExtraSlot {
                uniform,
                group,
                cells: AtomicU32::new(1),
            }
        });
        f(&e.uniform, &e.group, &e.cells)
    }

    /// Make `slot` now, if it is one made when first drawn, so the thread
    /// that draws it never makes it (the main thread does this for the
    /// `Slot::Map`s an output window will draw: a new layer at a GO would
    /// otherwise cost the window a buffer and a bind group).
    pub fn ensure_slot(&self, slot: Slot) {
        self.with_slot(slot, |_, _, _| ());
    }

    /// How many `Slot::View`s have been made (for the tests).
    #[cfg(test)]
    pub(crate) fn extra_slots(&self) -> usize {
        self.extra.lock().map(|e| e.len()).unwrap_or(0)
    }

    /// Whether a picture has been written into it.
    pub fn is_filled(&self) -> bool {
        self.filled.load(Ordering::Acquire)
    }

    fn mark_filled(&self) {
        let n = WRITES.fetch_add(1, Ordering::Relaxed) + 1;
        self.stamp.store(n, Ordering::Release);
        self.filled.store(true, Ordering::Release);
    }

    /// Which picture it holds: a new stamp for each picture written (or drawn)
    /// into it, unique across textures; 0 before the first.
    pub fn stamp(&self) -> u64 {
        self.stamp.load(Ordering::Acquire)
    }

    /// Upload a yuv420p frame (Y plane followed by U and V), or for a wide
    /// texture a yuv420p10le one (two bytes a sample).
    pub fn upload_yuv(&self, queue: &wgpu::Queue, data: &[u8]) {
        let Planes::Yuv(p) = &self.planes else { return };
        let s = self.sample_bytes();
        let ylen = (self.width * self.height) as usize * s as usize;
        let clen = ((self.width / 2) * (self.height / 2)) as usize * s as usize;
        if data.len() < ylen + 2 * clen {
            return;
        }
        write_plane(queue, &p[0], &data[..ylen], s);
        write_plane(queue, &p[1], &data[ylen..ylen + clen], s);
        write_plane(queue, &p[2], &data[ylen + clen..ylen + 2 * clen], s);
        self.mark_filled();
    }

    /// Bytes a sample: 2 for a wide texture, else 1.
    fn sample_bytes(&self) -> u32 {
        if self.wide { 2 } else { 1 }
    }

    /// Set where (on an output placed by `geometry`) and how opaquely this
    /// layer draws for `slot`.
    #[allow(clippy::too_many_arguments)]
    pub fn write_uniform(
        &self,
        queue: &wgpu::Queue,
        slot: Slot,
        geometry: &Geometry,
        opacity: f32,
        look: &Look,
        mix: &crate::layer_mix::LayerMix,
        past_white: bool,
    ) {
        let Look {
            fit,
            transform,
            color,
            fx,
        } = look;
        let rows = self.rows();
        let (kc, ks) = color
            .key
            .as_ref()
            .map_or(([0.0; 4], [0.0; 4]), color::key_uniforms);
        let place = layer_placement(
            fit_rect((self.width, self.height), geometry.canvas, *fit),
            geometry.canvas,
            transform,
        );
        let (grid, mx, my, points) = mesh_uniforms(geometry.mesh.as_deref());
        let u = LayerUniform {
            rect: place.rect,
            opacity,
            mode: self.sample_mode(),
            key_on: u32::from(color.key.is_some()),
            past_white: u32::from(past_white),
            r: rows[0],
            g: rows[1],
            b: rows[2],
            h: geometry.warp,
            pin: geometry.pin,
            xf: place.xf,
            uvr: place.uvr,
            cm: color::color_matrix(color),
            kc,
            ks,
            grid,
            slice: geometry.slice,
            fx0: [fx.blur, fx.sharpen, fx.pixel, fx.negative],
            fx1: [
                fx.vignette,
                fx.softness,
                1.0 / self.width.max(1) as f32,
                1.0 / self.height.max(1) as f32,
            ],
            mix: crate::layer_mix::MixUniform::of(mix, geometry.canvas),
            mx,
            my,
            mesh: points,
        };
        self.with_slot(slot, |buffer, _, cells| {
            cells.store(grid[0], Ordering::Relaxed);
            queue.write_buffer(buffer, 0, u.used());
        });
    }

    /// Draw for `slot` with the compositor pipeline already set on `pass`.
    pub fn draw(&self, slot: Slot, pass: &mut wgpu::RenderPass) {
        let n = self.with_slot(slot, |_, group, cells| {
            pass.set_bind_group(0, group, &[]);
            cells.load(Ordering::Relaxed)
        });
        pass.draw(0..6 * n * n, 0..1);
    }

    pub fn upload_rgba(&self, queue: &wgpu::Queue, data: &[u8]) {
        let Planes::Rgba(t) = &self.planes else {
            return;
        };
        let px = 4 * self.sample_bytes();
        if data.len() >= (self.width * self.height * px) as usize {
            write_plane(queue, t, data, px);
            self.mark_filled();
        }
    }
}

/// How a layer is fitted, moved and coloured on its output.
#[derive(Clone, Copy)]
pub struct Look {
    pub fit: Fit,
    pub transform: LayerTransform,
    pub color: ColorAdjust,
    pub fx: VideoFx,
}

pub struct DrawLayer<'a> {
    pub texture: &'a LayerTexture,
    pub opacity: f32,
    pub fit: Fit,
    pub transform: LayerTransform,
    pub color: ColorAdjust,
    pub fx: VideoFx,
    /// Its blend mode and masks (`layer_mix::PLAIN` for none).
    pub mix: &'a crate::layer_mix::LayerMix,
}

/// Where an output's picture (its canvas) lands on a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Geometry {
    /// Pixel size of the output's canvas, which layers are fitted to.
    pub canvas: (u32, u32),
    /// Maps the canvas onto the screen (sub display area and corner pin).
    /// With a mesh it is only the display's placement on the screen.
    pub warp: Homography,
    /// The output's own corner pin, onto its display or sub display,
    /// whose edges clip it.
    pub pin: Homography,
    /// The output's mesh warp, which does the work of `pin` when there is one.
    pub mesh: Option<Arc<Mesh>>,
    /// Where the mesh sees the picture, for a display showing part of a
    /// bigger one: (left, top, 1 / width, 1 / height) of the part. The whole
    /// picture is `WHOLE`.
    pub slice: [f32; 4],
}

impl Geometry {
    /// The part of the picture a mesh sees when it sees all of it.
    pub const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
}

/// One output's layers as drawn on a screen.
pub struct DrawGroup<'a> {
    pub layers: Vec<DrawLayer<'a>>,
    pub geometry: Geometry,
}

/// NDC rectangle for a `tex`-sized image placed in a `win`-sized window.
pub fn fit_rect(tex: (u32, u32), win: (u32, u32), fit: Fit) -> [f32; 4] {
    let (tw, th) = (tex.0.max(1) as f32, tex.1.max(1) as f32);
    let (ww, wh) = (win.0.max(1) as f32, win.1.max(1) as f32);
    let (sx, sy) = match fit {
        Fit::Stretch => (1.0, 1.0),
        // (One a newer NewQ wrote is fitted as `Contain`.)
        Fit::Contain | Fit::Cover | Fit::Other(_) => {
            let s = if fit == Fit::Cover {
                (ww / tw).max(wh / th)
            } else {
                (ww / tw).min(wh / th)
            };
            (tw * s / ww, th * s / wh)
        }
    };
    [-sx, sy, sx, -sy]
}

impl Gpu {
    /// Draw layers (bottom to top) over black into `target`, then fade the
    /// edges if `blend` says so. `slot` is the window's own: windows showing
    /// the same layers must pass different ones.
    pub fn composite(
        &self,
        pipeline: &wgpu::RenderPipeline,
        slot: Slot,
        target: &wgpu::TextureView,
        groups: &[DrawGroup],
        blend: Option<&BlendPass>,
    ) -> wgpu::CommandBuffer {
        self.composite_past_white(pipeline, slot, target, groups, blend, false)
    }

    /// `composite`, with half-float layers (an EXR's) keeping their light
    /// past SDR white when `past_white` (a 16-bit window presenting PQ or
    /// HLG, `deep::WindowKit`); everywhere else it is clipped at white
    /// before opacity and the edge blend touch it.
    pub fn composite_past_white(
        &self,
        pipeline: &wgpu::RenderPipeline,
        slot: Slot,
        target: &wgpu::TextureView,
        groups: &[DrawGroup],
        blend: Option<&BlendPass>,
        past_white: bool,
    ) -> wgpu::CommandBuffer {
        for g in groups {
            for l in &g.layers {
                l.texture.write_uniform(
                    &self.queue,
                    slot,
                    &g.geometry,
                    l.opacity,
                    &Look {
                        fit: l.fit,
                        transform: l.transform,
                        color: l.color,
                        fx: l.fx,
                    },
                    l.mix,
                    past_white,
                );
            }
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("composite"),
            });
        // With a black-level lift the layers and the fade go into the
        // blend's own texture, which the lift pass reads (it adds light, so
        // must see the picture) and draws to `target` lifted. Without one,
        // exactly the commands of 0.29.
        // (A match's matrix reads the picture too: the colour pass.)
        let lift = blend.filter(|b| b.lifting() || b.colouring()).map(|b| {
            let size = target.texture().size();
            (b, b.scratch(&self.device, (size.width, size.height)))
        });
        let drawn_into = match &lift {
            Some((_, s)) => &s.view,
            None => target,
        };
        // Layers that use Normal and no mask record exactly what they did
        // before blend modes; a blended one draws its frame through a
        // scratch picture (`layer_mix`).
        let layers: Vec<&DrawLayer> = groups
            .iter()
            .flat_map(|g| &g.layers)
            .filter(|l| l.opacity > 0.0)
            .collect();
        self.compositor
            .mix
            .record(&mut encoder, pipeline, slot, drawn_into, &layers, |pass| {
                if let Some(b) = blend {
                    b.record(pass);
                }
            });
        if let Some((b, scratch)) = &lift {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("black-level lift"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            b.record_after(&mut pass, scratch);
        }
        encoder.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rss_mb() -> u64 {
        let mut sys = sysinfo::System::new();
        let me = sysinfo::Pid::from_u32(std::process::id());
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[me]), true);
        sys.process(me).map_or(0, |p| p.memory() >> 20)
    }

    /// Uploads are held until the next submit, so with no window drawing (a
    /// Mac's background window) a minute of video was gigabytes. `flush_uploads`
    /// lets them go; without it 200 frames of 1080p held about 1.5 GB.
    #[test]
    fn flushing_uploads_keeps_memory_from_piling_up_when_nothing_is_drawn() {
        let Some(gpu) = Gpu::headless() else { return };
        let tex = LayerTexture::new_rgba(&gpu, 1920, 1080);
        let frame = vec![7u8; 1920 * 1080 * 4];
        let before = rss_mb();
        for _ in 0..200 {
            tex.upload_rgba(&gpu.queue, &frame);
            gpu.flush_uploads();
        }
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        let grew = rss_mb().saturating_sub(before);
        assert!(
            grew < 400,
            "memory grew by {grew} MB over 200 uploaded frames"
        );
    }

    #[test]
    fn fit_rect_letterboxes_and_crops() {
        // 16:9 video in a 4:3 window → letterbox top/bottom.
        let r = fit_rect((1920, 1080), (1024, 768), Fit::Contain);
        assert!((r[2] - 1.0).abs() < 1e-5);
        assert!(r[1] < 1.0);
        let r = fit_rect((1920, 1080), (1024, 768), Fit::Cover);
        assert!((r[1] - 1.0).abs() < 1e-5);
        assert!(r[2] > 1.0);
        assert_eq!(
            fit_rect((10, 10), (100, 50), Fit::Stretch),
            [-1.0, 1.0, 1.0, -1.0]
        );
    }

    /// Apply a placement's transform to an NDC point.
    fn xf(p: &LayerPlacement, x: f32, y: f32) -> (f32, f32) {
        (
            p.xf[0][0] * x + p.xf[0][1] * y + p.xf[0][2],
            p.xf[1][0] * x + p.xf[1][1] * y + p.xf[1][2],
        )
    }

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!(
            (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4,
            "{a:?} != {b:?}"
        );
    }

    #[test]
    fn default_transform_changes_nothing() {
        let fitted = fit_rect((1920, 1080), (1920, 1080), Fit::Contain);
        let p = layer_placement(fitted, (1920, 1080), &LayerTransform::default());
        // A crop that isn't a number is no crop, not a panic on the render thread.
        let odd = LayerTransform {
            crop: [f32::NAN, f32::INFINITY, f32::NAN, 0.1],
            ..Default::default()
        };
        let q = layer_placement(fitted, (1920, 1080), &odd);
        assert!(q.uvr.iter().all(|v| v.is_finite()), "{:?}", q.uvr);
        assert_eq!(p.rect, fitted);
        assert_eq!(p.uvr, [0.0, 0.0, 1.0, 1.0]);
        near(xf(&p, 0.3, -0.7), (0.3, -0.7));
    }

    #[test]
    fn scale_and_offset_move_the_picture() {
        let t = LayerTransform {
            x: 0.25,
            y: -0.1,
            scale_x: 0.5,
            scale_y: 0.5,
            ..Default::default()
        };
        let p = layer_placement([-1.0, 1.0, 1.0, -1.0], (1920, 1080), &t);
        // The top-left corner of a full-canvas picture: halved, then shifted
        // a quarter of the width right and a tenth of the height up.
        near(xf(&p, -1.0, 1.0), (-0.5 + 0.5, 0.5 + 0.2));
        // A negative scale mirrors.
        let m = LayerTransform {
            scale_x: -1.0,
            ..Default::default()
        };
        let p = layer_placement([-1.0, 1.0, 1.0, -1.0], (1920, 1080), &m);
        near(xf(&p, -1.0, 1.0), (1.0, 1.0));
    }

    #[test]
    fn rotation_is_clockwise_and_keeps_pixel_proportions() {
        let t = LayerTransform {
            rotation: 90.0,
            ..Default::default()
        };
        let canvas = (1920, 1080);
        let p = layer_placement([-1.0, 1.0, 1.0, -1.0], canvas, &t);
        let a = 1920.0 / 1080.0;
        // The middle of the right edge swings down to the bottom, a full
        // half-width (in pixels) below the centre.
        near(xf(&p, 1.0, 0.0), (0.0, -a));
        // The top-middle swings to the right, half a height from the centre in pixels.
        near(xf(&p, 0.0, 1.0), (1.0 / a, 0.0));
        // Lengths in pixels are preserved: the pixel distance from the centre is unchanged.
        let (x, y) = xf(&p, 0.6, 0.3);
        let before = (0.6 * a).hypot(0.3);
        let after = (x * a).hypot(y);
        assert!((before - after).abs() < 1e-4);
    }

    #[test]
    fn crop_trims_the_rect_and_the_texture_together() {
        let t = LayerTransform {
            crop: [0.1, 0.2, 0.3, 0.0],
            ..Default::default()
        };
        let p = layer_placement([-1.0, 1.0, 1.0, -1.0], (1920, 1080), &t);
        assert_eq!(p.uvr, [0.1, 0.2, 0.7, 1.0]);
        let [x0, y0, x1, y1] = p.rect;
        assert!((x0 - -0.8).abs() < 1e-5 && (x1 - 0.4).abs() < 1e-5);
        assert!((y0 - 0.6).abs() < 1e-5 && (y1 - -1.0).abs() < 1e-5);
        // Cropping everything still leaves a sliver rather than nothing.
        let all = LayerTransform {
            crop: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        };
        let p = layer_placement([-1.0, 1.0, 1.0, -1.0], (1920, 1080), &all);
        assert!(p.uvr[2] > p.uvr[0] && p.uvr[3] > p.uvr[1]);
    }

    #[test]
    fn corner_pin_maps_the_unit_square_onto_the_corners() {
        let close =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        let id = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert!(close(project(&id, 0.3, 0.7), [0.3, 0.7]));
        for c in [
            [[0.1, 0.05], [0.95, 0.0], [1.0, 1.0], [0.0, 0.9]],
            [[0.2, 0.0], [0.8, 0.0], [1.0, 1.0], [0.0, 1.0]], // classic keystone
            [[0.1, 0.1], [0.6, 0.1], [0.6, 0.4], [0.1, 0.4]], // affine (scale + move)
        ] {
            let h = corner_pin(&c);
            assert!(close(project(&h, 0.0, 0.0), c[0]));
            assert!(close(project(&h, 1.0, 0.0), c[1]));
            assert!(close(project(&h, 1.0, 1.0), c[2]));
            assert!(close(project(&h, 0.0, 1.0), c[3]));
        }
        // Perspective, not a stretch: the picture's centre lands where the
        // quad's diagonals cross. For this keystone (narrow at the top) that is
        // y = 2/7, well above the corners' average height of 0.5.
        let h = corner_pin(&[[0.3, 0.0], [0.7, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert!(close(project(&h, 0.5, 0.5), [0.5, 2.0 / 7.0]));
        // Degenerate corners fall back to the identity.
        assert_eq!(corner_pin(&[[0.5, 0.5]; 4]), IDENTITY);
    }

    #[test]
    fn corner_pin_inside_a_sub_display_composes() {
        let close =
            |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        // A sub display on the right half of the screen...
        let area = [[0.5, 0.0], [1.0, 0.0], [1.0, 1.0], [0.5, 1.0]];
        let region = corner_pin(&area);
        // ...with an un-pinned output fills exactly that half.
        let full = compose(&region, &IDENTITY);
        for (i, c) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
            .iter()
            .enumerate()
        {
            assert!(close(project(&full, c[0], c[1]), area[i]));
        }
        // A keystone pin is applied within the sub display.
        let pin = [[0.2, 0.0], [0.8, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let h = compose(&region, &corner_pin(&pin));
        assert!(close(project(&h, 0.0, 0.0), [0.6, 0.0]));
        assert!(close(project(&h, 1.0, 0.0), [0.9, 0.0]));
        assert!(close(project(&h, 1.0, 1.0), [1.0, 1.0]));
        let mid = project(&corner_pin(&pin), 0.3, 0.6);
        assert!(close(
            project(&h, 0.3, 0.6),
            project(&region, mid[0], mid[1])
        ));
        // A non-rectangular area keeps its perspective too.
        let trapezoid = [[0.1, 0.1], [0.4, 0.2], [0.4, 0.8], [0.1, 0.9]];
        let h = compose(&corner_pin(&trapezoid), &IDENTITY);
        assert!(close(project(&h, 1.0, 1.0), trapezoid[2]));
    }

    #[test]
    fn yuv_matrix_maps_black_and_white() {
        for m in [ColorMatrix::Bt601, ColorMatrix::Bt709, ColorMatrix::Bt2020] {
            let rows = yuv_rows(m);
            let eval = |y: f32, u: f32, v: f32| rows.map(|r| r[0] * y + r[1] * u + r[2] * v + r[3]);
            let black = eval(16.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0);
            let white = eval(235.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0);
            for c in black {
                assert!(c.abs() < 1e-4);
            }
            for c in white {
                assert!((c - 1.0).abs() < 1e-4);
            }
        }
    }

    // ----- The shader, run for real --------------------------------------------------

    /// No instance names its objects through `VK_EXT_debug_utils` unless
    /// `WGPU_DEBUG` asks for it, debug build or not (see `with_env`).
    #[test]
    fn instances_never_name_their_objects_unless_asked() {
        let desc = super::with_env(wgpu::InstanceDescriptor::new_without_display_handle());
        let asked = std::env::var("WGPU_DEBUG").is_ok_and(|v| v != "0");
        assert_eq!(desc.flags.contains(wgpu::InstanceFlags::DEBUG), asked);
    }

    /// A GPU with no window, if this machine has one (or a software one).
    /// `NEWQ_REQUIRE_GPU` makes having none a failure instead of a skip.
    fn test_gpu() -> Option<Gpu> {
        let try_make = || -> Option<Gpu> {
            let instance = wgpu::Instance::new(super::with_env(
                wgpu::InstanceDescriptor::new_without_display_handle(),
            ));
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    apply_limit_buckets: false,
                }))
                .ok()?;
            let (device, queue) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("test"),
                    required_features: features_for(&adapter),
                    required_limits:
                        wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
                    ..Default::default()
                }))
                .ok()?;
            let compositor = Arc::new(Compositor::new(&device));
            Some(Gpu {
                lost: DeviceLost::watch(&device),
                instance,
                adapter,
                device,
                queue,
                compositor,
                gate: Arc::default(),
            })
        };
        let gpu = try_make();
        if gpu.is_none() && std::env::var_os("NEWQ_REQUIRE_GPU").is_some() {
            panic!("NEWQ_REQUIRE_GPU is set but there is no GPU adapter");
        }
        gpu
    }

    /// A 4x4 BC1 block of one colour (565), the picture a Hap frame is.
    fn bc1_solid(rgb565: u16) -> [u8; 8] {
        let c = rgb565.to_le_bytes();
        [c[0], c[1], c[0], c[1], 0, 0, 0, 0]
    }

    #[test]
    fn hap_textures_are_drawn_as_the_colours_they_hold() {
        let Some(gpu) = test_gpu() else { return };
        if !gpu
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            // No block-compressed textures here: Hap plays as other video does.
            return;
        }
        let plain = ColorAdjust::default();
        // BC1: pure red, and a blue.
        let tex = LayerTexture::new_bc(&gpu, 4, 4, HapFormat::Dxt1);
        assert!(tex.is_bc(HapFormat::Dxt1) && tex.is_bc_any() && !tex.is_rgba());
        tex.upload_bc(&gpu.queue, &bc1_solid(0xF800));
        let px = render_tex(&gpu, &tex, (4, 4), 1.0, &plain);
        assert!(
            px[0] >= 250 && px[1] <= 4 && px[2] <= 4 && px[3] == 255,
            "{px:?}"
        );
        tex.upload_bc(&gpu.queue, &bc1_solid(0x001F));
        let px = render_tex(&gpu, &tex, (4, 4), 1.0, &plain);
        assert!(px[2] >= 250 && px[0] <= 4, "{px:?}");
        // BC3 with alpha: half transparent green over black comes out half as bright.
        let tex = LayerTexture::new_bc(&gpu, 4, 4, HapFormat::Dxt5);
        let mut block = [0u8; 16];
        block[0] = 128; // alpha 128 for every pixel (both endpoints the same)
        block[1] = 128;
        block[8..10].copy_from_slice(&0x07E0u16.to_le_bytes());
        block[10..12].copy_from_slice(&0x07E0u16.to_le_bytes());
        tex.upload_bc(&gpu.queue, &block);
        let px = render_tex(&gpu, &tex, (4, 4), 1.0, &plain);
        assert!((i32::from(px[1]) - 128).abs() <= 3 && px[0] <= 3, "{px:?}");
        // Hap Q: YCoCg. Y = 0.5 in alpha, Co = Cg = 0 (128/255 stored), scale 0:
        // a grey of one half.
        let tex = LayerTexture::new_bc(&gpu, 4, 4, HapFormat::Dxt5YCoCg);
        let mut block = [0u8; 16];
        block[0] = 128;
        block[1] = 128;
        // Colour endpoints: red 128/255 and green 128/255 (565: 16/31, 32/63), blue 0.
        let c = (16u16 << 11) | (32 << 5);
        block[8..10].copy_from_slice(&c.to_le_bytes());
        block[10..12].copy_from_slice(&c.to_le_bytes());
        tex.upload_bc(&gpu.queue, &block);
        let px = render_tex(&gpu, &tex, (4, 4), 1.0, &plain);
        for v in &px[..3] {
            assert!((i32::from(*v) - 128).abs() <= 6, "{px:?}");
        }
        // A texture kind is not another's.
        assert!(!tex.is_bc(HapFormat::Dxt1));
    }

    #[test]
    fn a_destroyed_device_is_noticed() {
        let Some(gpu) = test_gpu() else { return };
        assert!(gpu.lost.why().is_none());
        gpu.device.destroy();
        let t0 = std::time::Instant::now();
        while gpu.lost.why().is_none() && t0.elapsed().as_secs() < 5 {
            let _ = gpu.device.poll(wgpu::PollType::Poll);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(gpu.lost.why().is_some_and(|w| w.contains("Destroyed")));
    }

    /// Draw a 2×2 layer of one colour over black through the real compositor
    /// and read back a pixel.
    fn render_solid(gpu: &Gpu, px: [u8; 4], opacity: f32, color: &ColorAdjust) -> [u8; 4] {
        let tex = LayerTexture::new_rgba(gpu, 2, 2);
        tex.upload_rgba(&gpu.queue, &px.repeat(4));
        render_tex(gpu, &tex, (2, 2), opacity, color)
    }

    /// Draw `tex` (a picture of `size`, stretched over a target of that size) and
    /// read back its first pixel.
    fn render_tex(
        gpu: &Gpu,
        tex: &LayerTexture,
        size: (u32, u32),
        opacity: f32,
        color: &ColorAdjust,
    ) -> [u8; 4] {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let pipeline = gpu.compositor.pipeline(&gpu.device, format);
        let pin = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        let groups = [DrawGroup {
            layers: vec![DrawLayer {
                texture: tex,
                opacity,
                fit: Fit::Stretch,
                transform: LayerTransform::default(),
                color: *color,
                fx: VideoFx::default(),
                mix: &crate::layer_mix::PLAIN,
            }],
            geometry: Geometry {
                canvas: size,
                warp: pin,
                pin,
                mesh: None,
                slice: Geometry::WHOLE,
            },
        }];
        let draw = gpu.composite(&pipeline, Slot::Window(0), &view, &groups, None);
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: 256 * u64::from(size.1),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(size.1),
                },
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        gpu.submit([draw, encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let data = slice.get_mapped_range().expect("mapped");
        [data[0], data[1], data[2], data[3]]
    }

    /// What the reference maths says the pixel should come out as over black.
    fn expected(px: [u8; 4], opacity: f32, color: &ColorAdjust) -> [u8; 3] {
        let rgb = [px[0], px[1], px[2]].map(|v| f32::from(v) / 255.0);
        let (out, alpha) = color::apply(rgb, color);
        out.map(|v| (v * alpha * opacity * 255.0).round() as u8)
    }

    #[test]
    fn the_shader_adjusts_and_keys_as_the_reference_maths_says() {
        use crate::show::ChromaKey;
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the shader test");
            return;
        };
        let adjust = |f: &dyn Fn(&mut ColorAdjust)| {
            let mut c = ColorAdjust::default();
            f(&mut c);
            c
        };
        let green = Some(ChromaKey {
            color: [0, 255, 0],
            tolerance: 0.2,
            softness: 0.1,
            spill: 0.8,
        });
        let cases: Vec<([u8; 4], f32, ColorAdjust)> = vec![
            ([200, 100, 50, 255], 1.0, ColorAdjust::default()),
            ([200, 100, 50, 255], 0.5, ColorAdjust::default()),
            ([200, 100, 50, 255], 1.0, adjust(&|c| c.brightness = 0.2)),
            ([200, 100, 50, 255], 1.0, adjust(&|c| c.contrast = 1.5)),
            ([200, 100, 50, 255], 1.0, adjust(&|c| c.saturation = 0.0)),
            ([200, 100, 50, 255], 1.0, adjust(&|c| c.hue = 120.0)),
            (
                [90, 160, 200, 255],
                1.0,
                adjust(&|c| {
                    c.brightness = -0.1;
                    c.contrast = 1.3;
                    c.saturation = 1.6;
                    c.hue = -40.0;
                }),
            ),
            ([0, 255, 0, 255], 1.0, adjust(&|c| c.key = green)),
            ([230, 160, 130, 255], 1.0, adjust(&|c| c.key = green)),
            ([180, 220, 120, 255], 1.0, adjust(&|c| c.key = green)),
            (
                [60, 190, 70, 255],
                0.8,
                adjust(&|c| {
                    c.key = green;
                    c.saturation = 1.4;
                }),
            ),
        ];
        for (px, opacity, color) in &cases {
            let got = render_solid(&gpu, *px, *opacity, color);
            let want = expected(*px, *opacity, color);
            for i in 0..3 {
                assert!(
                    (i16::from(got[i]) - i16::from(want[i])).abs() <= 3,
                    "{px:?} opacity {opacity} {color:?}: got {got:?}, want {want:?}"
                );
            }
        }
        // And the key really does clear the screen colour: black remains.
        let keyed = render_solid(&gpu, [0, 255, 0, 255], 1.0, &adjust(&|c| c.key = green));
        assert!(keyed[0] < 3 && keyed[1] < 3 && keyed[2] < 3, "{keyed:?}");
    }

    /// Draw a `size`×`size` layer (size a multiple of 64) through `geometry`
    /// over black and read the whole picture back.
    fn render_picture(gpu: &Gpu, pixels: &[u8], size: u32, geometry: Geometry) -> Vec<u8> {
        render_faded(gpu, pixels, size, geometry, None)
    }

    /// A picture drawn with picture effects.
    fn render_fx(gpu: &Gpu, pixels: &[u8], size: u32, fx: VideoFx) -> Vec<u8> {
        render_all(gpu, pixels, size, identity_geometry(size), None, fx)
    }

    /// `render_picture`, with the edges faded.
    fn render_faded(
        gpu: &Gpu,
        pixels: &[u8],
        size: u32,
        geometry: Geometry,
        blend: Option<EdgeBlend>,
    ) -> Vec<u8> {
        render_all(gpu, pixels, size, geometry, blend, VideoFx::default())
    }

    fn render_all(
        gpu: &Gpu,
        pixels: &[u8],
        size: u32,
        geometry: Geometry,
        blend: Option<EdgeBlend>,
        fx: VideoFx,
    ) -> Vec<u8> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let tex = LayerTexture::new_rgba(gpu, size, size);
        tex.upload_rgba(&gpu.queue, pixels);
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let pipeline = gpu.compositor.pipeline(&gpu.device, format);
        let groups = [DrawGroup {
            layers: vec![DrawLayer {
                texture: &tex,
                opacity: 1.0,
                fit: Fit::Stretch,
                transform: LayerTransform::default(),
                color: ColorAdjust::default(),
                fx,
                mix: &crate::layer_mix::PLAIN,
            }],
            geometry,
        }];
        let fade = BlendPass::new(&gpu.device, format);
        let faded = blend.map(|b| {
            fade.set(&gpu.queue, &b);
            &fade
        });
        let draw = gpu.composite(&pipeline, Slot::Window(0), &view, &groups, faded);
        let row = size * 4;
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * size),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(size),
                },
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        gpu.submit([draw, encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let data = slice.get_mapped_range().expect("mapped");
        data.to_vec()
    }

    #[test]
    fn the_shader_puts_the_picture_where_the_mesh_maths_says() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the mesh shader test");
            return;
        };
        const SIZE: u32 = 64;
        // A picture whose red is how far across and green how far down.
        let mut pixels = Vec::new();
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (u, v) = (
                    (x as f32 + 0.5) / SIZE as f32,
                    (y as f32 + 0.5) / SIZE as f32,
                );
                pixels.extend_from_slice(&[(u * 255.0) as u8, (v * 255.0) as u8, 0, 255]);
            }
        }
        let identity = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        // A mesh with lines in odd places, and bent.
        let mut mesh = Mesh::grid(4, 3);
        mesh.insert_column(0.2).unwrap();
        *mesh.point_mut(2, 1) = [0.62, 0.45];
        *mesh.point_mut(3, 1) = [0.78, 0.55];
        *mesh.point_mut(1, 2) = [0.28, 0.92];
        *mesh.point_mut(0, 0) = [0.04, 0.03];
        assert!(mesh.is_valid());
        let out = render_picture(
            &gpu,
            &pixels,
            SIZE,
            Geometry {
                canvas: (SIZE, SIZE),
                warp: identity,
                pin: identity,
                mesh: Some(Arc::new(mesh.clone())),
                slice: Geometry::WHOLE,
            },
        );
        let at = |x: u32, y: u32| {
            let i = ((y * SIZE + x) * 4) as usize;
            [out[i], out[i + 1], out[i + 2], out[i + 3]]
        };
        let mut checked = 0;
        for (u, v) in [
            (0.15, 0.2),
            (0.4, 0.3),
            (0.5, 0.5),
            (0.7, 0.45),
            (0.85, 0.6),
            (0.3, 0.8),
            (0.6, 0.85),
            (0.9, 0.15),
        ] {
            let d = mesh.eval(u, v);
            let (x, y) = (
                (d[0] * SIZE as f32).floor() as u32,
                (d[1] * SIZE as f32).floor() as u32,
            );
            let px = at(x, y);
            let want = [u * 255.0, v * 255.0];
            assert!(
                (f32::from(px[0]) - want[0]).abs() < 12.0
                    && (f32::from(px[1]) - want[1]).abs() < 12.0
                    && px[3] == 255,
                "picture ({u}, {v}) should be at display {d:?} (pixel {x},{y}) as {want:?}, found {px:?}"
            );
            checked += 1;
        }
        assert_eq!(checked, 8);
        // Outside the mesh's shape, where its corner is pulled in, it is black.
        assert_eq!(at(0, 0)[..3], [0, 0, 0]);
    }

    #[test]
    fn a_33_by_33_mesh_is_drawn_where_the_mesh_maths_says() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the fine mesh shader test");
            return;
        };
        const SIZE: u32 = 128;
        let pixels = gradient(SIZE);
        let identity = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        // A fine ripple only a fine mesh can make: every point moved, by a
        // wave of 4 periods across, shrunk a little so the edges are inside.
        let mut mesh = Mesh::grid(mesh::MAX_LINES, mesh::MAX_LINES);
        for k in 0..mesh.points.len() {
            let [x, y] = mesh.points[k];
            let wave = 0.02 * (x * std::f32::consts::TAU * 4.0).sin();
            mesh.points[k] = [0.05 + 0.9 * x, 0.05 + 0.9 * y + wave];
        }
        assert!(mesh.is_valid() && mesh.cols() == 33);
        let out = render_picture(
            &gpu,
            &pixels,
            SIZE,
            Geometry {
                canvas: (SIZE, SIZE),
                warp: identity,
                pin: identity,
                mesh: Some(Arc::new(mesh.clone())),
                slice: Geometry::WHOLE,
            },
        );
        let at = |x: u32, y: u32| {
            let i = ((y * SIZE + x) * 4) as usize;
            [out[i], out[i + 1], out[i + 2], out[i + 3]]
        };
        let mut checked = 0;
        for i in 1..12 {
            for j in 1..12 {
                let (u, v) = (i as f32 / 12.0, j as f32 / 12.0);
                let d = mesh.eval(u, v);
                let (x, y) = (
                    (d[0] * SIZE as f32).floor() as u32,
                    (d[1] * SIZE as f32).floor() as u32,
                );
                let px = at(x, y);
                let want = [u * 255.0, v * 255.0];
                // Within 3 pixels of 128 (6 steps of 255 a pixel: 2 each way
                // at most, plus rounding), as the 9-line test's 12 steps at 64.
                assert!(
                    (f32::from(px[0]) - want[0]).abs() < 12.0
                        && (f32::from(px[1]) - want[1]).abs() < 12.0
                        && px[3] == 255,
                    "picture ({u}, {v}) should be at {d:?} (pixel {x},{y}) as {want:?}, found {px:?}"
                );
                checked += 1;
            }
        }
        assert_eq!(checked, 121);
        // Outside the shrunk shape: black.
        assert_eq!(at(1, 1)[..3], [0, 0, 0]);
    }

    #[test]
    fn the_shaders_room_for_a_mesh_is_what_the_uniform_holds() {
        assert!(SHADER.contains(&format!("mx: array<vec4<f32>, {LINE_VECS}>")));
        assert!(SHADER.contains(&format!("my: array<vec4<f32>, {LINE_VECS}>")));
        assert!(SHADER.contains(&format!("mesh: array<vec4<f32>, {MESH_VECS}>")));
        // Small enough for the least a graphics card must offer a uniform.
        assert!(
            std::mem::size_of::<LayerUniform>()
                <= wgpu::Limits::downlevel_defaults().max_uniform_buffer_binding_size as usize
        );
        assert_eq!(std::mem::size_of::<LayerUniform>() % 16, 0);
        // Up to 9 lines, cut as finely as before; finer meshes more finely.
        assert_eq!(mesh_cells(9), MESH_CELLS);
        assert_eq!(mesh_cells(2), MESH_CELLS);
        assert_eq!(mesh_cells(33), 128);
        // A layer with no mesh writes none of it; one with a mesh writes its
        // points and no more.
        let (grid, mx, my, mesh) = mesh_uniforms(None);
        let mut u: LayerUniform = bytemuck::Zeroable::zeroed();
        (u.grid, u.mx, u.my, u.mesh) = (grid, mx, my, mesh);
        assert_eq!(u.used().len(), std::mem::offset_of!(LayerUniform, mx));
        let m = Mesh::grid(3, 3);
        let (grid, mx, my, mesh) = mesh_uniforms(Some(&m));
        (u.grid, u.mx, u.my, u.mesh) = (grid, mx, my, mesh);
        assert_eq!(
            u.used().len(),
            std::mem::offset_of!(LayerUniform, mesh) + 5 * 16
        );
    }

    /// A `SIZE`-square picture whose red is how far across and green how far down.
    fn gradient(size: u32) -> Vec<u8> {
        let mut pixels = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let (u, v) = (
                    (x as f32 + 0.5) / size as f32,
                    (y as f32 + 0.5) / size as f32,
                );
                pixels.extend_from_slice(&[(u * 255.0) as u8, (v * 255.0) as u8, 0, 255]);
            }
        }
        pixels
    }

    fn identity_geometry(size: u32) -> Geometry {
        let identity = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        Geometry {
            canvas: (size, size),
            warp: identity,
            pin: identity,
            mesh: None,
            slice: Geometry::WHOLE,
        }
    }

    #[test]
    fn the_edges_fade_as_the_blend_maths_says() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the blend shader test");
            return;
        };
        const SIZE: u32 = 64;
        let white = vec![255u8; (SIZE * SIZE * 4) as usize];
        let blend = EdgeBlend {
            left: 0.25,
            right: 0.1,
            top: 0.2,
            bottom: 0.0,
            gamma: 2.2,
            black: 0.0,
            map: None,
            light: None,
        };
        let out = render_faded(
            &gpu,
            &white,
            SIZE,
            identity_geometry(SIZE),
            Some(blend.clone()),
        );
        let at = |x: u32, y: u32| out[((y * SIZE + x) * 4) as usize];
        for (x, y) in [
            (0, 32),
            (3, 32),
            (8, 32),
            (15, 32),
            (32, 32),
            (60, 32),
            (63, 32),
            (32, 0),
            (32, 5),
            (32, 63),
            (2, 3),
        ] {
            let want = crate::blend::mask(
                &blend,
                (x as f32 + 0.5) / SIZE as f32,
                (y as f32 + 0.5) / SIZE as f32,
            ) * 255.0;
            let got = f32::from(at(x, y));
            assert!(
                (got - want).abs() <= 3.0,
                "pixel ({x},{y}): {got} but {want}"
            );
        }
        // Alpha is left alone, and no blend leaves the picture as it was.
        assert_eq!(out[3], 255);
        let plain = render_faded(&gpu, &white, SIZE, identity_geometry(SIZE), None);
        assert!(plain.iter().all(|&b| b == 255));
    }

    /// A blend map (camera alignment's, `blend::BlendMap`): the shader's
    /// fade is the reference's (bilinear in light between the map's points,
    /// then the gamma, times the edges' fade) at every pixel; a pass set
    /// again without one draws the edges' fade alone, with the 0.35 shader.
    #[test]
    fn a_blend_map_fades_as_the_reference_says() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the blend map test");
            return;
        };
        const SIZE: u32 = 64;
        let white = vec![255u8; (SIZE * SIZE * 4) as usize];
        // A ramp across, steeper further down, with a dip.
        let (cols, rows) = (9usize, 5usize);
        let values: Vec<f32> = (0..rows)
            .flat_map(|j| {
                (0..cols).map(move |i| {
                    let ramp = i as f32 / (cols - 1) as f32 * (0.7 + 0.15 * j as f32);
                    if (i, j) == (4, 2) { 0.2 } else { ramp.min(1.0) }
                })
            })
            .collect();
        let map = Arc::new(crate::blend::BlendMap::new(cols, rows, &values).unwrap());
        let blend = EdgeBlend {
            top: 0.1,
            gamma: 2.2,
            map: Some(map),
            ..EdgeBlend::default()
        };
        let out = render_faded(
            &gpu,
            &white,
            SIZE,
            identity_geometry(SIZE),
            Some(blend.clone()),
        );
        let mut worst = 0.0f32;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let want = crate::blend::mask(
                    &blend,
                    (x as f32 + 0.5) / SIZE as f32,
                    (y as f32 + 0.5) / SIZE as f32,
                ) * 255.0;
                let got = f32::from(out[((y * SIZE + x) * 4) as usize]);
                worst = worst.max((got - want).abs());
            }
        }
        assert!(worst <= 2.0, "a pixel is {worst} steps from the reference");
        assert_eq!(out[3], 255);
        // Set again without the map: the edges' pass, as before.
        let fade = BlendPass::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        // Two complementary maps' light, through the shader's gamma and the
        // 8-bit picture, adds up to one at every pixel (within the steps of
        // 8 bits through the gamma: 0.012).
        let ramp: Vec<f32> = (0..rows)
            .flat_map(|j| {
                (0..cols).map(move |i| {
                    let t = i as f32 / (cols - 1) as f32;
                    (t * t * (3.0 - 2.0 * t) * (0.8 + 0.05 * j as f32)).min(1.0)
                })
            })
            .collect();
        let other: Vec<f32> = ramp.iter().map(|v| 1.0 - v).collect();
        let pair = |values: &[f32]| {
            let m = Arc::new(crate::blend::BlendMap::new(cols, rows, values).unwrap());
            render_faded(
                &gpu,
                &white,
                SIZE,
                identity_geometry(SIZE),
                Some(EdgeBlend {
                    gamma: 2.2,
                    map: Some(m),
                    ..EdgeBlend::default()
                }),
            )
        };
        let (a, b) = (pair(&ramp), pair(&other));
        let mut off = 0.0f32;
        for k in (0..a.len()).step_by(4) {
            let light = |v: u8| (v as f32 / 255.0).powf(2.2);
            off = off.max((light(a[k]) + light(b[k]) - 1.0).abs());
        }
        assert!(off <= 0.012, "the two maps' light is {off} from one");
        // No map yet: nothing of the map's is made (no shader compiled).
        fade.set(
            &gpu.queue,
            &EdgeBlend {
                map: None,
                ..blend.clone()
            },
        );
        assert!(!fade.made_map_kit());
        fade.set(&gpu.queue, &blend);
        assert!(fade.made_map_kit());
        assert!(fade.mapping.load(std::sync::atomic::Ordering::Relaxed));
        let edges = EdgeBlend {
            map: None,
            ..blend.clone()
        };
        fade.set(&gpu.queue, &edges);
        assert!(!fade.mapping.load(std::sync::atomic::Ordering::Relaxed));
        let a = render_faded(&gpu, &white, SIZE, identity_geometry(SIZE), Some(edges));
        for y in 0..SIZE {
            let want = crate::blend::signal(((y as f32 + 0.5) / SIZE as f32) / 0.1, 2.2);
            let got = f32::from(a[((y * SIZE + 32) * 4) as usize]) / 255.0;
            assert!(
                (got - want).abs() <= 2.0 / 255.0,
                "row {y}: {got} but {want}"
            );
        }
    }

    /// A brightness and colour match on a card (lavapipe): a picture of
    /// many colours through a gain map, channel gains and the edges' fade
    /// (one draw), with a blend map on the same grid, and through a 3 × 3
    /// (the colour pass) with and without a black-level lift, each pixel
    /// within 2 steps of `blend::drawn_rgb` (through the colour pass, of it
    /// with the faded picture at 8 bits, as the pass reads it). None, or one that changes nothing,
    /// makes nothing and draws byte for byte what the blend drew before.
    #[test]
    fn a_light_match_draws_as_the_reference_says() {
        use crate::blend::{BlendMap, LightMatch};
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the light match test");
            return;
        };
        // (64: a row of the read-back is 256 bytes, as copies need.)
        const SIZE: u32 = 64;
        let signal = |x: u32, y: u32| -> [u8; 3] {
            [
                (x * 255 / (SIZE - 1)) as u8,
                (y * 255 / (SIZE - 1)) as u8,
                (((x + y) * 7) % 256) as u8,
            ]
        };
        let mut pixels = Vec::new();
        for y in 0..SIZE {
            for x in 0..SIZE {
                pixels.extend_from_slice(&signal(x, y));
                pixels.push(255);
            }
        }
        let (cols, rows) = (5usize, 4usize);
        let gains: Vec<f32> = (0..cols * rows)
            .map(|k| 0.55 + 0.45 * ((k * 37 % 11) as f32 / 10.0))
            .collect();
        let shares: Vec<f32> = (0..cols * rows)
            .map(|k| ((k % cols) as f32 / (cols - 1) as f32 + 0.2).min(1.0))
            .collect();
        let gain_map = BlendMap::new(cols, rows, &gains).unwrap();
        let light = |matrix| {
            Some(Arc::new(LightMatch::new(
                Some(gain_map.clone()),
                [1.0, 0.82, 0.64],
                matrix,
            )))
        };
        let matrix = [0.86, 0.1, 0.0, 0.04, 0.9, 0.02, -0.03, 0.05, 0.92];
        let cases = [
            (
                "gains and channels",
                EdgeBlend {
                    gamma: 2.2,
                    light: light(None),
                    ..EdgeBlend::default()
                },
                2.0,
            ),
            (
                "with a blend map and a faded edge",
                EdgeBlend {
                    top: 0.15,
                    gamma: 2.4,
                    map: Some(Arc::new(BlendMap::new(cols, rows, &shares).unwrap())),
                    light: light(None),
                    ..EdgeBlend::default()
                },
                2.0,
            ),
            (
                "with a faded edge and a black-level lift (the lift pass)",
                EdgeBlend {
                    left: 0.2,
                    gamma: 2.2,
                    black: 0.02,
                    light: light(None),
                    ..EdgeBlend::default()
                },
                2.0,
            ),
            (
                "with a matrix",
                EdgeBlend {
                    gamma: 2.2,
                    light: light(Some(matrix)),
                    ..EdgeBlend::default()
                },
                2.0,
            ),
            (
                "with a matrix and a black-level lift",
                EdgeBlend {
                    left: 0.2,
                    gamma: 2.2,
                    black: 0.02,
                    light: light(Some(matrix)),
                    ..EdgeBlend::default()
                },
                2.0,
            ),
        ];
        for (what, blend, most) in cases {
            // (A pass that reads the 8-bit picture: the matrix's or the lift's.)
            let colour =
                blend.light.as_ref().is_some_and(|l| l.matrix().is_some()) || blend.lifts();
            let out = render_faded(
                &gpu,
                &pixels,
                SIZE,
                identity_geometry(SIZE),
                Some(blend.clone()),
            );
            let mut worst = 0.0f32;
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let s = signal(x, y).map(|v| v as f32 / 255.0);
                    let (u, v) = (
                        (x as f32 + 0.5) / SIZE as f32,
                        (y as f32 + 0.5) / SIZE as f32,
                    );
                    let want = crate::blend::drawn_rgb(&blend, u, v, s);
                    let k = ((y * SIZE + x) * 4) as usize;
                    for c in 0..3 {
                        let got = f32::from(out[k + c]) / 255.0;
                        let steps = (got - want[c]).abs() * 255.0;
                        // Through the colour pass (which reads the faded
                        // picture at 8 bits) a result near black can be
                        // steps off in signal for almost no light: there
                        // the light counts, within 0.002 of white's.
                        let light = |s: f32| s.powf(blend.gamma);
                        let near = colour && (light(got) - light(want[c])).abs() <= 0.002;
                        if !near {
                            worst = worst.max(steps);
                        }
                    }
                    assert_eq!(out[k + 3], 255, "{what}");
                }
            }
            assert!(
                worst <= most,
                "{what}: a pixel is {worst} steps from the reference"
            );
        }
        // None, or one that changes nothing: nothing of the match's is
        // made, and the bytes are the plain blend's.
        let plain = EdgeBlend {
            left: 0.2,
            gamma: 2.2,
            black: 0.02,
            ..EdgeBlend::default()
        };
        let before = render_faded(
            &gpu,
            &pixels,
            SIZE,
            identity_geometry(SIZE),
            Some(plain.clone()),
        );
        let same = EdgeBlend {
            light: Some(Arc::new(LightMatch::new(
                Some(BlendMap::new(2, 2, &[1.0; 4]).unwrap()),
                [1.0; 3],
                Some(crate::blend::IDENTITY3),
            ))),
            ..plain.clone()
        };
        let after = render_faded(
            &gpu,
            &pixels,
            SIZE,
            identity_geometry(SIZE),
            Some(same.clone()),
        );
        assert!(
            before == after,
            "a match that changes nothing changed the picture"
        );
        let fade = BlendPass::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        fade.set(&gpu.queue, &plain);
        fade.set(&gpu.queue, &same);
        assert_eq!(fade.made_light_kits(), (false, false));
        let lit = EdgeBlend {
            light: light(None),
            ..plain.clone()
        };
        fade.set(&gpu.queue, &lit);
        assert_eq!(fade.made_light_kits(), (true, false));
        assert!(fade.lighting.load(std::sync::atomic::Ordering::Relaxed) && !fade.colouring());
        fade.set(
            &gpu.queue,
            &EdgeBlend {
                light: light(Some(matrix)),
                ..plain.clone()
            },
        );
        assert_eq!(fade.made_light_kits(), (true, true));
        assert!(fade.colouring());
        // Back without: the plain fade and lift again.
        fade.set(&gpu.queue, &plain);
        assert!(!fade.lighting.load(std::sync::atomic::Ordering::Relaxed) && !fade.colouring());
        assert!(fade.lifting());
    }

    /// A shader goes through naga's HLSL and MSL writers, as wgpu does on
    /// Windows and the Mac: a first check that those systems take it.
    fn written_for_direct3d_and_metal(source: &str, what: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{what} doesn't read: {e}"));
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{what} isn't valid: {e:?}"));
        for model in [
            naga::back::hlsl::ShaderModel::V5_1,
            naga::back::hlsl::ShaderModel::V6_0,
        ] {
            let options = naga::back::hlsl::Options {
                shader_model: model,
                ..Default::default()
            };
            let mut hlsl = String::new();
            naga::back::hlsl::Writer::new(&mut hlsl, &options, &Default::default())
                .write(&module, &info, None)
                .unwrap_or_else(|e| panic!("{what}, HLSL {model:?}: {e}"));
        }
        naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default())
            .unwrap_or_else(|e| panic!("{what}, MSL: {e}"));
    }

    #[test]
    fn the_fade_and_the_lift_shaders_are_written_for_direct3d_and_metal() {
        written_for_direct3d_and_metal(BLEND_SHADER, "the fade");
        written_for_direct3d_and_metal(MAP_BLEND_SHADER, "the fade with a blend map");
        written_for_direct3d_and_metal(LIFT_SHADER, "the black-level lift");
        written_for_direct3d_and_metal(SHADER, "the compositor");
        written_for_direct3d_and_metal(
            crate::layer_mix::MIX_SHADER,
            "the compositor with blend modes and masks",
        );
        written_for_direct3d_and_metal(crate::layer_mix::BLIT_SHADER, "the blended picture's blit");
        written_for_direct3d_and_metal(LIGHT_SHADER, "the fade with a light match");
        written_for_direct3d_and_metal(COLOUR_SHADER, "the colour match's pass");
        written_for_direct3d_and_metal(SHADER, "the compositor");
    }

    /// A dark picture (red across, green down, both under a quarter).
    fn dark_gradient(size: u32) -> Vec<u8> {
        gradient(size)
            .chunks(4)
            .flat_map(|p| [p[0] / 5, p[1] / 5, 7, 255])
            .collect()
    }

    #[test]
    fn the_black_level_lift_raises_the_floor_outside_the_fades_and_off_draws_as_before() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the black-level lift test");
            return;
        };
        const SIZE: u32 = 64;
        let pixels = dark_gradient(SIZE);
        let blend = EdgeBlend {
            left: 0.25,
            right: 0.1,
            top: 0.2,
            bottom: 0.0,
            gamma: 2.2,
            black: 0.0,
            map: None,
            light: None,
        };
        let draw =
            |b: EdgeBlend| render_faded(&gpu, &pixels, SIZE, identity_geometry(SIZE), Some(b));
        // Off, every way a show can say it, draws the same bytes: no level,
        // a level that isn't a number, below none; and a level with no fade
        // to match draws what no blend draws.
        let off = draw(blend.clone());
        for black in [f32::NAN, -0.5, f32::NEG_INFINITY] {
            assert!(
                draw(EdgeBlend {
                    black,
                    ..blend.clone()
                }) == off,
                "black {black}"
            );
        }
        let none = render_faded(&gpu, &pixels, SIZE, identity_geometry(SIZE), None);
        let lift_alone = EdgeBlend {
            black: 0.05,
            ..EdgeBlend::default()
        };
        assert!(
            render_faded(
                &gpu,
                &pixels,
                SIZE,
                identity_geometry(SIZE),
                Some(lift_alone)
            ) == none
        );
        // The fade alone still draws what the blend maths says (the lift
        // pass isn't recorded: `lifting` false).
        let fade = BlendPass::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
        fade.set(&gpu.queue, &blend);
        assert!(!fade.lifting.load(std::sync::atomic::Ordering::Relaxed));
        // On: inside the fades byte for byte as off; outside, the floor
        // raised as `blend::drawn` says; alpha left alone.
        let lifted = EdgeBlend {
            black: 0.01,
            ..blend
        };
        let on = draw(lifted.clone());
        let k = crate::blend::drawn(&lifted, 0.5, 0.5, 0.0);
        assert!(k > 0.1, "a 1% black lifts the floor to {k}");
        let mut raised = 0;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (u, v) = (
                    (x as f32 + 0.5) / SIZE as f32,
                    (y as f32 + 0.5) / SIZE as f32,
                );
                let i = ((y * SIZE + x) * 4) as usize;
                assert_eq!(on[i + 3], 255, "alpha at ({x},{y})");
                if crate::blend::lift(&lifted, u, v) == 0.0 {
                    assert_eq!(on[i..i + 4], off[i..i + 4], "in a fade at ({x},{y})");
                    continue;
                }
                raised += 1;
                for c in 0..3 {
                    let s = f32::from(pixels[i + c]) / 255.0;
                    let want = crate::blend::drawn(&lifted, u, v, s) * 255.0;
                    let got = f32::from(on[i + c]);
                    assert!(
                        (got - want).abs() <= 2.0,
                        "({x},{y}) channel {c}: {got}, not {want}"
                    );
                }
            }
        }
        assert!(raised > 1000, "the lift is drawn ({raised} pixels)");
    }

    /// A mid grey is lifted in light, not in signal: with a 3% black at
    /// gamma 2.2, 128 is drawn as (l + (1 - l) s^2.2)^(1/2.2), 134 (the
    /// overlap's light within `b · s^gamma`), not 154 as a signal floor drew
    /// it, nor left at 128; inside the fade it is faded only.
    #[test]
    fn the_black_level_lift_lifts_a_mid_grey_in_light() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the black-level lift test");
            return;
        };
        const SIZE: u32 = 64;
        let pixels = [128u8, 128, 128, 255].repeat((SIZE * SIZE) as usize);
        let blend = EdgeBlend {
            left: 0.25,
            gamma: 2.2,
            black: 0.03,
            ..EdgeBlend::default()
        };
        let on = render_faded(
            &gpu,
            &pixels,
            SIZE,
            identity_geometry(SIZE),
            Some(blend.clone()),
        );
        let off = render_faded(
            &gpu,
            &pixels,
            SIZE,
            identity_geometry(SIZE),
            Some(EdgeBlend {
                black: 0.0,
                ..blend
            }),
        );
        let s = 128.0f32 / 255.0;
        let l = crate::blend::lift_light(0.03);
        let want = (l + (1.0 - l) * s.powf(2.2)).powf(1.0 / 2.2) * 255.0;
        assert!((want - 134.0).abs() < 1.0, "{want}");
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = ((y * SIZE + x) * 4) as usize;
                let u = (x as f32 + 0.5) / SIZE as f32;
                if u < 0.25 {
                    assert_eq!(on[i..i + 4], off[i..i + 4], "in the fade at ({x},{y})");
                    continue;
                }
                for c in 0..3 {
                    let got = f32::from(on[i + c]);
                    assert!(
                        (got - want).abs() <= 1.0,
                        "({x},{y}) channel {c}: {got}, not {want}"
                    );
                }
                assert_eq!(on[i + 3], 255);
            }
        }
    }

    #[test]
    fn a_display_shows_its_part_of_a_picture_with_or_without_a_mesh() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the slice shader test");
            return;
        };
        const SIZE: u32 = 64;
        let pixels = gradient(SIZE);
        // The part of the picture from 0.5 across for half its width, all its height.
        let area = [0.5f32, 0.0, 0.5, 1.0];
        let part = [
            [1.0 / area[2], 0.0, -area[0] / area[2], 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        for meshed in [false, true] {
            let mut g = identity_geometry(SIZE);
            if meshed {
                g.mesh = Some(Arc::new(Mesh::grid(3, 3)));
                g.slice = [area[0], area[1], 1.0 / area[2], 1.0 / area[3]];
            } else {
                g.pin = part;
                g.warp = part;
            }
            let out = render_picture(&gpu, &pixels, SIZE, g);
            for (x, y) in [(2u32, 10u32), (20, 30), (40, 50), (60, 5)] {
                let i = ((y * SIZE + x) * 4) as usize;
                // The display's pixel x is at 0.5 + 0.5 * x / SIZE of the picture.
                let want_u = area[0] + area[2] * (x as f32 + 0.5) / SIZE as f32;
                let want_v = (y as f32 + 0.5) / SIZE as f32;
                let (r, g) = (f32::from(out[i]), f32::from(out[i + 1]));
                assert!(
                    (r - want_u * 255.0).abs() <= 8.0 && (g - want_v * 255.0).abs() <= 8.0,
                    "mesh={meshed} pixel ({x},{y}): {r},{g} but {},{}",
                    want_u * 255.0,
                    want_v * 255.0
                );
            }
        }
    }

    /// Stream a red picture for 12 frames through real FFmpeg, drawing each
    /// frame `slow` longer than it needs, and check the last frame is red.
    fn stream_a_red_picture(slow: std::time::Duration) {
        use crate::media::ffmpeg::Ffmpeg;
        use crate::render::{CaptureThread, OutputGroup, OutputLayer};
        use crate::show::StreamKind;
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the stream test");
            return;
        };
        let Some(ff) = Ffmpeg::locate() else {
            if std::env::var_os("NEWQ_REQUIRE_MEDIA").is_some() {
                panic!("NEWQ_REQUIRE_MEDIA is set but ffmpeg was not found");
            }
            eprintln!("no ffmpeg; skipping the stream test");
            return;
        };
        let dir = std::env::temp_dir().join(format!("newq_test_stream_{}", slow.as_millis()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.rgba");
        let _ = std::fs::remove_file(&out);
        let size = (64u32, 36u32);
        let kind = StreamKind::Custom {
            args: format!(
                "-frames:v 12 -f rawvideo -pix_fmt rgba \"{}\"",
                out.display()
            ),
        };
        let thread =
            CaptureThread::spawn_slow(gpu.clone(), Slot::Capture(0), size, 30, ff, kind, slow)
                .unwrap();
        // A red picture, drawn at the stream's size from a 2×2 layer.
        let tex = LayerTexture::new_rgba(&gpu, 2, 2);
        tex.upload_rgba(&gpu.queue, &[255, 0, 0, 255].repeat(4));
        let identity = corner_pin(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        thread.submit(vec![OutputGroup {
            layers: vec![OutputLayer {
                texture: Arc::new(tex),
                opacity: 1.0,
                fit: Fit::Stretch,
                transform: LayerTransform::default(),
                color: ColorAdjust::default(),
                fx: VideoFx::default(),
                mix: Default::default(),
            }],
            geometry: Geometry {
                canvas: (1920, 1080),
                warp: identity,
                pin: identity,
                mesh: None,
                slice: Geometry::WHOLE,
            },
        }]);
        let want = (size.0 * size.1 * 4 * 12) as u64;
        let t0 = std::time::Instant::now();
        while std::fs::metadata(&out).map_or(0, |m| m.len()) < want {
            assert!(
                t0.elapsed().as_secs() < 15,
                "no frames arrived (failure: {:?})",
                thread.failure()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        thread.stop();
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(bytes.len() as u64, want, "twelve whole frames");
        // The last frame is the red picture, all over.
        let last = &bytes[bytes.len() - (size.0 * size.1 * 4) as usize..];
        for px in last.chunks(4).step_by(97) {
            assert_eq!(px, [255, 0, 0, 255], "{px:?}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_stream_sends_the_picture_to_ffmpeg() {
        stream_a_red_picture(std::time::Duration::ZERO);
    }

    /// Drawing slower than a frame lasts leaves the loop no time to wait, and
    /// it once never took up the picture, so the stream stayed black.
    #[test]
    fn a_stream_still_takes_up_its_picture_when_drawing_is_slower_than_a_frame() {
        stream_a_red_picture(std::time::Duration::from_millis(90));
    }

    #[test]
    fn a_stream_that_ffmpeg_refuses_is_reported() {
        use crate::media::ffmpeg::Ffmpeg;
        use crate::render::CaptureThread;
        use crate::show::StreamKind;
        let Some(gpu) = test_gpu() else { return };
        let Some(ff) = Ffmpeg::locate() else { return };
        let size = (64u32, 36u32);
        let kind = StreamKind::Custom {
            args: "-f no_such_format nowhere".into(),
        };
        // FFmpeg may refuse at once or as soon as a frame arrives; either way
        // the reason comes back.
        let thread = CaptureThread::spawn(gpu, Slot::Capture(1), size, 30, ff, kind).unwrap();
        let t0 = std::time::Instant::now();
        let reason = loop {
            if let Some(why) = thread.failure() {
                break why;
            }
            assert!(t0.elapsed().as_secs() < 15, "nothing was reported");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(!reason.is_empty());
        assert!(
            !reason.contains("Broken pipe") || reason.contains("FFmpeg"),
            "{reason}"
        );
    }

    /// Stress: a server that accepts the connection and never answers (a hung
    /// MediaMTX, a firewall that drops replies). How long does Stop take, and is any
    /// FFmpeg left? Run on purpose: `cargo test --release stress_stop -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn stress_stop_while_the_server_never_answers() {
        use crate::media::ffmpeg::Ffmpeg;
        use crate::render::CaptureThread;
        use crate::show::{ServerProtocol, StreamKind};
        let Some(gpu) = test_gpu() else { return };
        let Some(ff) = Ffmpeg::locate() else { return };
        let hole = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = hole.local_addr().unwrap().port();
        let held = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let h2 = held.clone();
        std::thread::spawn(move || {
            for s in hole.incoming().flatten() {
                h2.lock().push(s); // keep it open, say nothing
            }
        });
        let tag = format!("hole{}", std::process::id());
        let mut kind = StreamKind::server(ServerProtocol::Rtsp);
        if let StreamKind::Server {
            port: p,
            path,
            encoder,
            ..
        } = &mut kind
        {
            *p = port;
            *path = tag.clone();
            *encoder = std::env::var("NEWQ_STRESS_ENCODER").unwrap_or_default();
        }
        let size = (1920u32, 1080u32);
        let thread = CaptureThread::spawn(gpu, Slot::Capture(1), size, 30, ff, kind).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        eprintln!(
            "after 4 s: running={} failure={:?}",
            thread.is_running(),
            thread.failure()
        );
        let t = std::time::Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            thread.stop();
            let _ = tx.send(());
        });
        let stopped = rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok();
        eprintln!("stop() returned: {stopped} after {:?}", t.elapsed());
        std::thread::sleep(std::time::Duration::from_secs(1));
        let mut sys = sysinfo::System::new();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
        );
        let left: Vec<u32> = sys
            .processes()
            .values()
            .filter(|p| p.cmd().iter().any(|a| a.to_string_lossy().contains(&tag)))
            .map(|p| p.pid().as_u32())
            .collect();
        eprintln!("ffmpeg left behind: {left:?}");
        for pid in &left {
            if let Some(p) = sys.process(sysinfo::Pid::from_u32(*pid)) {
                p.kill();
            }
        }
        assert!(stopped, "Stop never returned: the main loop would hang");
        assert!(t.elapsed().as_secs() < 10, "Stop took {:?}", t.elapsed());
        assert!(left.is_empty());
    }

    /// A picture of `size` square: black on the left half, white on the right.
    fn half_and_half(size: u32) -> Vec<u8> {
        let mut pixels = Vec::new();
        for _y in 0..size {
            for x in 0..size {
                let v = if x < size / 2 { 0 } else { 255 };
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        pixels
    }

    fn px(out: &[u8], size: u32, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * size + x) * 4) as usize;
        [out[i], out[i + 1], out[i + 2]]
    }

    #[test]
    fn blur_softens_an_edge_and_leaves_flat_colour_alone() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the effects shader test");
            return;
        };
        const SIZE: u32 = 64;
        let plain = render_fx(&gpu, &half_and_half(SIZE), SIZE, VideoFx::default());
        assert_eq!(px(&plain, SIZE, SIZE / 2 - 1, 30)[0], 0);
        assert_eq!(px(&plain, SIZE, SIZE / 2, 30)[0], 255);
        let fx = VideoFx {
            blur: 10.0,
            ..Default::default()
        };
        let blurred = render_fx(&gpu, &half_and_half(SIZE), SIZE, fx);
        // Either side of the edge is now grey, in between the two.
        let (a, b) = (
            px(&blurred, SIZE, SIZE / 2 - 2, 30)[0],
            px(&blurred, SIZE, SIZE / 2 + 1, 30)[0],
        );
        assert!(a > 20 && a < 140 && b > 120 && b < 235 && a < b, "{a} {b}");
        // Well away from the edge it is as it was, and the middle is half way.
        assert!(px(&blurred, SIZE, 4, 30)[0] < 6);
        assert!(px(&blurred, SIZE, SIZE - 5, 30)[0] > 249);
        // Flat colour stays flat and the same colour.
        let flat: Vec<u8> = [90u8, 140, 200, 255].repeat((SIZE * SIZE) as usize);
        let out = render_fx(&gpu, &flat, SIZE, fx);
        for (x, y) in [(2, 2), (32, 32), (60, 10)] {
            let p = px(&out, SIZE, x, y);
            assert!(
                (i32::from(p[0]) - 90).abs() <= 2 && (i32::from(p[2]) - 200).abs() <= 2,
                "{p:?}"
            );
        }
    }

    #[test]
    fn sharpen_pushes_edges_apart_and_pixelate_makes_blocks() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the effects shader test");
            return;
        };
        const SIZE: u32 = 64;
        // A grey step: dark grey then light grey.
        let mut step = Vec::new();
        for _y in 0..SIZE {
            for x in 0..SIZE {
                let v = if x < SIZE / 2 { 100 } else { 150 };
                step.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let fx = VideoFx {
            sharpen: 1.0,
            ..Default::default()
        };
        let out = render_fx(&gpu, &step, SIZE, fx);
        let (dark, light) = (
            px(&out, SIZE, SIZE / 2 - 1, 30)[0],
            px(&out, SIZE, SIZE / 2, 30)[0],
        );
        assert!(dark < 92 && light > 158, "overshoots: {dark} {light}");
        assert_eq!(px(&out, SIZE, 10, 30)[0], 100, "flat parts are unchanged");
        // Blocks of 16: every pixel in a block is the same, and different
        // blocks of a gradient differ.
        let ramp = gradient(SIZE);
        let fx = VideoFx {
            pixel: 16.0,
            ..Default::default()
        };
        let out = render_fx(&gpu, &ramp, SIZE, fx);
        assert_eq!(px(&out, SIZE, 17, 17), px(&out, SIZE, 30, 30));
        assert_ne!(px(&out, SIZE, 5, 5), px(&out, SIZE, 50, 5));
    }

    #[test]
    fn negative_and_vignette_are_what_the_reference_maths_says() {
        let Some(gpu) = test_gpu() else {
            eprintln!("no GPU adapter here; skipping the effects shader test");
            return;
        };
        const SIZE: u32 = 64;
        let flat: Vec<u8> = [200u8, 100, 50, 255].repeat((SIZE * SIZE) as usize);
        let fx = VideoFx {
            negative: 1.0,
            ..Default::default()
        };
        let out = render_fx(&gpu, &flat, SIZE, fx);
        let p = px(&out, SIZE, 20, 20);
        assert!(
            (i32::from(p[0]) - 55).abs() <= 1
                && (i32::from(p[1]) - 155).abs() <= 1
                && (i32::from(p[2]) - 205).abs() <= 1,
            "{p:?}"
        );
        // Half way between: halfway to the inverse.
        let half = render_fx(
            &gpu,
            &flat,
            SIZE,
            VideoFx {
                negative: 0.5,
                ..Default::default()
            },
        );
        assert!((i32::from(px(&half, SIZE, 20, 20)[0]) - 127).abs() <= 2);
        // The vignette: the middle clear, the corners as the maths says.
        let white: Vec<u8> = [255u8; 4].repeat((SIZE * SIZE) as usize);
        let fx = VideoFx {
            vignette: 0.8,
            softness: 0.5,
            ..Default::default()
        };
        let out = render_fx(&gpu, &white, SIZE, fx);
        assert_eq!(px(&out, SIZE, 32, 32)[0], 255);
        for (x, y) in [(0u32, 0u32), (5, 40), (60, 20), (63, 63)] {
            let c = [
                (x as f32 + 0.5) / SIZE as f32,
                (y as f32 + 0.5) / SIZE as f32,
            ];
            let want = crate::fx::vignette_factor(c, 0.8, 0.5) * 255.0;
            let got = f32::from(px(&out, SIZE, x, y)[0]);
            assert!((got - want).abs() <= 3.0, "({x},{y}) {got} vs {want}");
        }
    }

    /// A target `size` square to composite into, and a way to read it back.
    struct Target {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        size: u32,
    }

    impl Target {
        fn new(gpu: &Gpu, size: u32) -> Target {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("target"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            Target {
                texture,
                view,
                size,
            }
        }

        /// The middle pixel, once everything submitted is done.
        fn middle(&self, gpu: &Gpu) -> [u8; 4] {
            let row = self.size * 4;
            let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: u64::from(row * self.size),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            encoder.copy_texture_to_buffer(
                self.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(self.size),
                    },
                },
                wgpu::Extent3d {
                    width: self.size,
                    height: self.size,
                    depth_or_array_layers: 1,
                },
            );
            gpu.submit([encoder.finish()]);
            let slice = readback.slice(..);
            slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            let data = slice.get_mapped_range().expect("mapped");
            let at = ((self.size / 2 * self.size + self.size / 2) * 4) as usize;
            [data[at], data[at + 1], data[at + 2], data[at + 3]]
        }
    }

    /// One cue playing on two displays (`MediaCue::also_on`, P9) is one engine
    /// layer on each, with its level there: drawn as the app draws it (a
    /// texture per instance, uploaded once, each window with a slot of its
    /// own), both windows' pictures are right from the one upload. With one
    /// slot for both, the second window's uniforms would be the first's too.
    #[test]
    fn one_instance_on_two_displays_is_uploaded_once_and_drawn_in_both_windows() {
        use crate::engine::{Engine, LayerSource};
        use crate::show::{CueKind, CueType, Show, Transition};
        use std::collections::HashMap;
        let Some(gpu) = test_gpu() else { return };
        // The engine: a text on displays 1 and 2, and one coming in on display 2
        // alone over 2 s, half way across.
        let mut show = Show::default();
        let (d1, d2) = (show.outputs[0].id, show.add_display());
        let text = |show: &mut Show, transition, fade, home, also: Vec<_>| {
            let mut c = show.make_cue(CueType::Text, None, show.cues.len());
            if let CueKind::Text(t) = &mut c.kind {
                t.text = "A".into();
                t.media.transition = transition;
                t.media.fade_in = fade;
                t.media.fade_out = 0.0;
                t.media.curve = crate::show::Curve::Linear;
                t.media.output = Some(home);
                t.media.also_on = also;
            }
            let id = c.id;
            show.cues.push(c);
            id
        };
        let shared = text(&mut show, Transition::Cut, 0.0, d1, vec![d2]);
        let late = text(&mut show, Transition::Crossfade, 2.0, d2, vec![]);
        let mut e = Engine::for_tests();
        let drawn = |e: &mut Engine| {
            let t0 = std::time::Instant::now();
            while !e.active.iter().all(|a| a.started) {
                assert!(t0.elapsed().as_secs() < 10, "never drawn");
                std::thread::sleep(std::time::Duration::from_millis(2));
                e.tick(&show, 0.0);
            }
        };
        e.fire(&show, shared);
        drawn(&mut e);
        e.fire(&show, late);
        drawn(&mut e);
        e.tick(&show, 0.0);
        e.tick(&show, 1.0);
        let instance_of = |id| e.active.iter().find(|a| a.cue_id == id).unwrap().instance;
        let (a, b) = (instance_of(shared), instance_of(late));
        let on = |o| {
            e.layers(o)
                .iter()
                .map(|l| {
                    assert!(matches!(l.source, LayerSource::Image(..)));
                    (l.instance, l.opacity)
                })
                .collect::<Vec<_>>()
        };
        let (one, two) = (on(d1), on(d2));
        assert_eq!(one, vec![(a, 1.0)]);
        assert_eq!(two.len(), 2);
        assert!(two[0].0 == a && (two[0].1 - 0.5).abs() < 0.02, "{two:?}");
        assert!(two[1].0 == b && (two[1].1 - 0.5).abs() < 0.02, "{two:?}");
        // The app's way: a texture per instance (here each its own solid
        // colour), uploaded when first met, whichever window meets it.
        const SIZE: u32 = 64;
        let mut textures: HashMap<u64, LayerTexture> = HashMap::new();
        let mut uploads: HashMap<u64, u32> = HashMap::new();
        let colour = |i: u64| {
            if i == a {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        };
        for (i, _) in one.iter().chain(&two) {
            textures.entry(*i).or_insert_with(|| {
                let t = LayerTexture::new_rgba(&gpu, SIZE, SIZE);
                t.upload_rgba(&gpu.queue, &colour(*i).repeat((SIZE * SIZE) as usize));
                *uploads.entry(*i).or_default() += 1;
                t
            });
        }
        assert_eq!(uploads.get(&a), Some(&1), "uploaded once for both windows");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = gpu.compositor.pipeline(&gpu.device, format);
        let draw = |layers: &[(u64, f32)], slot: Slot, target: &Target| {
            let groups = [DrawGroup {
                layers: layers
                    .iter()
                    .map(|(i, opacity)| DrawLayer {
                        texture: &textures[i],
                        opacity: *opacity,
                        fit: Fit::Stretch,
                        transform: LayerTransform::default(),
                        color: ColorAdjust::default(),
                        fx: VideoFx::default(),
                        mix: &crate::layer_mix::PLAIN,
                    })
                    .collect(),
                geometry: identity_geometry(SIZE),
            }];
            gpu.composite(&pipeline, slot, &target.view, &groups, None)
        };
        let near = |got: [u8; 4], want: [f32; 3]| {
            got.iter()
                .zip(want)
                .all(|(g, w)| (f32::from(*g) - w).abs() <= 4.0)
        };
        for same_slot in [false, true] {
            let (t1, t2) = (Target::new(&gpu, SIZE), Target::new(&gpu, SIZE));
            // Both windows' frames go in one submit, as the render threads'
            // can meet on the queue.
            let first = draw(&one, Slot::Window(0), &t1);
            let second = draw(&two, Slot::Window(if same_slot { 0 } else { 1 }), &t2);
            gpu.submit([first, second]);
            let (p1, p2) = (t1.middle(&gpu), t2.middle(&gpu));
            // Display 2: red at half, blue at half over it.
            let mixed = [63.75, 0.0, 127.5];
            assert!(near(p2, mixed), "display 2: {p2:?}");
            if same_slot {
                assert!(
                    !near(p1, [255.0, 0.0, 0.0]),
                    "one slot for both is not enough"
                );
            } else {
                assert!(near(p1, [255.0, 0.0, 0.0]), "display 1: {p1:?}");
            }
        }
        // Two more Preview panes drawing the same layer in one submit: their
        // slots are made when first drawn, each its own (not the first pane's).
        assert_eq!(textures[&a].extra_slots(), 0, "none made until drawn");
        let (t1, t2) = (Target::new(&gpu, SIZE), Target::new(&gpu, SIZE));
        let first = draw(&one, Slot::single(1), &t1);
        let second = draw(&two, Slot::tile(2, 5), &t2);
        gpu.submit([first, second]);
        let (p1, p2) = (t1.middle(&gpu), t2.middle(&gpu));
        assert!(near(p1, [255.0, 0.0, 0.0]), "pane 2: {p1:?}");
        assert!(near(p2, [63.75, 0.0, 127.5]), "pane 3: {p2:?}");
        assert_eq!(textures[&a].extra_slots(), 2);
        assert_eq!(textures[&b].extra_slots(), 1);
    }
}
