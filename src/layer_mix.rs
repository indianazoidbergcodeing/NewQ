//! Blend modes and masks in the compositor (`show::masks` is the model).
//!
//! A layer that uses Normal and no mask draws exactly as before: the plain
//! compositor pipeline, no other pass, nothing made (`LayerMix::is_plain`).
//! A masked layer in Normal draws in the same pass with the *over* pipeline
//! (`MIX_SHADER`'s `fs`, premultiplied blending): its shape (in the cue's
//! uv, feathered in the picture's pixels) and its mask picture (a mask
//! file's texture at the cue's uv; a track matte's texture where that layer
//! is drawn on the display's canvas) multiply its alpha. No extra pass.
//!
//! A layer in any other mode reads what is under it, so its frame is drawn
//! into a scratch picture of the target's size and format (`Scratch`, kept
//! per slot, let go when unused): the layers under it there, then the
//! scratch is copied to a second texture, the blended layer drawn over the
//! scratch by the *read* pipeline (no fixed blending: it `textureLoad`s what
//! is under it from the copy at its own pixel and writes the result), and
//! the layers above it after; then one pass blits the scratch to the target
//! and draws what is above the last blended layer and the edge blend there.
//! One copy per blended layer and one blit per frame, only while one plays.
//!
//! A wipe under way (`show::wipes`) is one more term of a layer's cover
//! (`wipe_cover`), in the display's canvas frame: the layer is drawn by the
//! over pipeline only while its wipe runs, and is plain again at its end.
//!
//! Colour: blended on the picture as the compositor holds it, display-
//! encoded (sRGB-curved) values 0..1, at 8 bits and at 16 (`deep.rs`'s
//! `Rgba16Float` holds the same encoded values; only an HDR present pass
//! makes light of them). That is how Photoshop, After Effects, QLab and
//! Watchout blend by default, and how a Multiply of a 50% grey darkens by
//! half what the audience sees. Results are clamped to 0..1, so a 16-bit
//! display gives what an 8-bit one does, only finer (an EXR's light past
//! white under a blended layer is clipped to white where they meet).

use crate::gpu::{DrawLayer, LayerTexture, Slot, fit_rect, layer_placement};
use crate::show::{BlendMode, Fit, LayerTransform, MaskShape, WipeAt};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How a layer is mixed with what is under it, as it is drawn: its blend
/// mode and masks with the mask picture's texture found.
#[derive(Clone, Default)]
pub struct LayerMix {
    pub blend: BlendMode,
    /// The shape mask (one this NewQ draws).
    pub shape: Option<MaskShape>,
    pub picture: Option<MaskSource>,
    /// The wipe it is entering by, while it is under way (`show::wipes`):
    /// it shows only where the wipe has reached, across the display.
    pub wipe: Option<WipeAt>,
}

/// A layer with Normal and no mask: what every layer was before.
pub static PLAIN: LayerMix = LayerMix {
    blend: BlendMode::Normal,
    shape: None,
    picture: None,
    wipe: None,
};

/// A mask picture as drawn: where its texture is, and what of it masks.
#[derive(Clone)]
pub struct MaskSource {
    pub from: MaskTexture,
    /// Its alpha masks (else its light, times its alpha).
    pub alpha: bool,
    pub invert: bool,
}

#[derive(Clone)]
pub enum MaskTexture {
    /// A mask file's picture, stretched over the cue's own picture.
    Own(Arc<LayerTexture>),
    /// Another layer of the display (a track matte), where it is drawn
    /// there, at its opacity.
    Layer {
        texture: Arc<LayerTexture>,
        fit: Fit,
        transform: LayerTransform,
        opacity: f32,
    },
    /// A track matte whose cue isn't up here: nothing shows through it
    /// (all of it, inverted).
    Missing,
    /// A mask file not read yet: nothing of the cue shows, inverted or not
    /// (never the whole picture at GO).
    NotReady,
}

impl LayerMix {
    /// Drawn exactly as before: Normal, no mask and no wipe under way.
    pub fn is_plain(&self) -> bool {
        self.blend.code() == 0
            && self.shape.is_none()
            && self.picture.is_none()
            && self.wipe.is_none()
    }

    /// Its blend mode reads what is under it (every mode but Normal).
    pub fn reads_under(&self) -> bool {
        self.blend.code() != 0
    }

    /// The texture its mask picture is drawn from, if it has one there.
    fn mask_texture(&self) -> Option<&Arc<LayerTexture>> {
        match &self.picture.as_ref()?.from {
            MaskTexture::Own(t) | MaskTexture::Layer { texture: t, .. } => Some(t),
            MaskTexture::Missing | MaskTexture::NotReady => None,
        }
    }

    /// The same as plain values, for telling a new picture (`render::Shot`).
    pub fn shot(&self) -> MixShot {
        MixShot {
            blend: self.blend.code(),
            shape: self
                .shape
                .as_ref()
                .map(|s| (s.kind.code(), s.safe(), s.invert)),
            picture: self.picture.as_ref().map(|p| {
                let from = match &p.from {
                    MaskTexture::Own(t) => {
                        (1, t.stamp(), Fit::Stretch, LayerTransform::default(), 1.0)
                    }
                    MaskTexture::Layer {
                        texture,
                        fit,
                        transform,
                        opacity,
                    } => (2, texture.stamp(), *fit, *transform, *opacity),
                    MaskTexture::Missing => (3, 0, Fit::Stretch, LayerTransform::default(), 0.0),
                    MaskTexture::NotReady => (4, 0, Fit::Stretch, LayerTransform::default(), 0.0),
                };
                (from, p.alpha, p.invert)
            }),
            wipe: self.wipe,
        }
    }
}

type PictureShot = ((u8, u64, Fit, LayerTransform, f32), bool, bool);

/// A layer's mix as plain values (`LayerMix::shot`).
#[derive(Clone, Debug, PartialEq)]
pub struct MixShot {
    blend: u32,
    shape: Option<(u32, [f32; 5], bool)>,
    picture: Option<PictureShot>,
    wipe: Option<WipeAt>,
}

/// The blend mode and masks in a layer's uniform (`gpu::LayerUniform::mix`;
/// the WGSL `Params` from `mix` to `mb`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MixUniform {
    /// (blend mode, shape (0 none, 1 rectangle, 2 ellipse), mask picture
    /// (0 none, 1 at the cue's uv, 2 a layer on the canvas, 3 a matte not
    /// there (nothing; all inverted), 4 a file not read yet (nothing)),
    /// the mask texture's kind as `layer_at`'s mode).
    pub mix: [u32; 4],
    /// The shape's middle and half size in the picture's uv.
    pub shape: [f32; 4],
    /// (feather as a share of the shorter side, shape inverted, picture
    /// inverted, alpha (else light)).
    pub mflags: [f32; 4],
    /// A track matte: the display's canvas (0..1) to where in the matte's
    /// picture (0..1), two rows; `mm0.w` its opacity.
    pub mm0: [f32; 4],
    pub mm1: [f32; 4],
    /// The part of the matte's texture its picture is (its crop).
    pub muvr: [f32; 4],
    /// The matte texture's YUV rows (a film's).
    pub mr: [f32; 4],
    pub mg: [f32; 4],
    pub mb: [f32; 4],
    /// A wipe under way (`show::wipes`): (shape (0 none, 1 a straight edge,
    /// 2 an iris, 3 a clock), how far it has gone (0..1), its soft edge (a
    /// share of its travel), the canvas's width over its height), and (a
    /// straight edge's steps across and down, 1 for an iris closing or a
    /// clock going anticlockwise, 1 for what a wipe covers (inverted)).
    pub wipe: [f32; 4],
    pub wdir: [f32; 4],
}

impl MixUniform {
    /// For a layer drawn with `mix` on a canvas of `canvas` pixels.
    pub fn of(mix: &LayerMix, canvas: (u32, u32)) -> MixUniform {
        let mut u = MixUniform {
            mix: [mix.blend.code(), 0, 0, 0],
            ..Default::default()
        };
        if let Some(w) = &mix.wipe {
            [u.wipe, u.wdir] = wipe_rows(w, canvas);
        }
        if let Some(s) = mix.shape.as_ref().filter(|s| s.draws()) {
            let [x, y, w, h, feather] = s.safe();
            u.mix[1] = s.kind.code();
            u.shape = [0.5 + x, 0.5 + y, w / 2.0, h / 2.0];
            u.mflags[0] = feather;
            u.mflags[1] = if s.invert { 1.0 } else { 0.0 };
        }
        let Some(p) = &mix.picture else {
            return u;
        };
        u.mflags[2] = if p.invert { 1.0 } else { 0.0 };
        u.mflags[3] = if p.alpha { 1.0 } else { 0.0 };
        match &p.from {
            MaskTexture::Own(t) => {
                u.mix[2] = 1;
                u.mix[3] = t.sample_mode();
                [u.mr, u.mg, u.mb] = t.rows();
            }
            MaskTexture::Layer {
                texture,
                fit,
                transform,
                opacity,
            } => match canvas_to_picture(texture, canvas, *fit, transform) {
                Some((m0, m1, uvr)) => {
                    u.mix[2] = 2;
                    u.mix[3] = texture.sample_mode();
                    let o = if opacity.is_finite() {
                        opacity.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    u.mm0 = [m0[0], m0[1], m0[2], o];
                    u.mm1 = [m1[0], m1[1], m1[2], 0.0];
                    u.muvr = uvr;
                    [u.mr, u.mg, u.mb] = texture.rows();
                }
                None => u.mix[2] = 3,
            },
            MaskTexture::Missing => u.mix[2] = 3,
            MaskTexture::NotReady => u.mix[2] = 4,
        }
        u
    }
}

/// Where on a layer's drawn picture (0..1 across its cropped rect: the
/// vertex stage's `c`) each point of the canvas (0..1) is, as two affine
/// rows, with the part of its texture drawn (`uvr`). None when it is drawn
/// as nothing (no size, or a scale of 0).
fn canvas_to_picture(
    texture: &LayerTexture,
    canvas: (u32, u32),
    fit: Fit,
    transform: &LayerTransform,
) -> Option<([f32; 3], [f32; 3], [f32; 4])> {
    let place = layer_placement(
        fit_rect((texture.width, texture.height), canvas, fit),
        canvas,
        transform,
    );
    let [rx0, ry0, rx1, ry1] = place.rect;
    let [[a, b, tx, _], [c, d, ty, _]] = place.xf;
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-9 || (rx1 - rx0).abs() < 1e-9 || (ry1 - ry0).abs() < 1e-9
    {
        return None;
    }
    // canvas (u, v) -> NDC -> the rect's own NDC (the transform undone) ->
    // the share of the rect: all affine, so three points give the rows.
    let at = |u: f32, v: f32| -> [f32; 2] {
        let (nx, ny) = (2.0 * u - 1.0, 1.0 - 2.0 * v);
        let (px, py) = (nx - tx, ny - ty);
        let x0 = (d * px - b * py) / det;
        let y0 = (-c * px + a * py) / det;
        [(x0 - rx0) / (rx1 - rx0), (y0 - ry0) / (ry1 - ry0)]
    };
    let o = at(0.0, 0.0);
    let ux = at(1.0, 0.0);
    let vy = at(0.0, 1.0);
    let rows = [
        [ux[0] - o[0], vy[0] - o[0], o[0]],
        [ux[1] - o[1], vy[1] - o[1], o[1]],
    ];
    rows.iter()
        .flatten()
        .all(|v| v.is_finite())
        .then_some((rows[0], rows[1], place.uvr))
}

/// A wipe's two rows of the uniform (`MixUniform::wipe`, `wdir`) on a
/// canvas of `canvas` pixels.
fn wipe_rows(w: &WipeAt, canvas: (u32, u32)) -> [[f32; 4]; 2] {
    let aspect = canvas.0.max(1) as f32 / canvas.1.max(1) as f32;
    let (dx, dy) = w.direction.steps();
    let back = if w.direction.reversed() { 1.0 } else { 0.0 };
    let inverse = if w.inverse { 1.0 } else { 0.0 };
    [
        [w.shape.code() as f32, w.progress, w.soft, aspect],
        [f32::from(dx), f32::from(dy), back, inverse],
    ]
}

/// Whether any cue of `show` is blended, masked or enters by a wipe (its
/// pipelines are then warmed ahead of its first frame, `MixKit::warm`).
pub fn show_mixes(show: &crate::show::Show) -> bool {
    show.cues.iter().any(|c| {
        c.kind.media().is_some_and(|m| {
            m.blend.code() != 0
                || m.mask.shape.is_some()
                || m.mask.picture.is_some()
                || m.transition.wipe_shape().is_some()
        })
    })
}

/// The blend and mask tail of the compositor's shader: `shader_head!` and
/// this make `MIX_SHADER`. Its `fs` is the over pipeline's (mode 0: masks
/// only) and the read pipeline's.
macro_rules! mix_tail {
    () => {
        r#"
// The mask picture's texture (group 1) and what is under the layer (group
// 2, a copy of the picture so far, read at the same pixel).
@group(1) @binding(0) var k0: texture_2d<f32>;
@group(1) @binding(1) var k1: texture_2d<f32>;
@group(1) @binding(2) var k2: texture_2d<f32>;
@group(1) @binding(3) var ks: sampler;
@group(2) @binding(0) var under: texture_2d<f32>;

// The mask picture's light (times its alpha) or alpha at `uv` of its texture.
fn mask_at(uv: vec2<f32>) -> f32 {
    var c = vec4<f32>(0.0);
    if (p.mix.w == 1u) {
        let yuv = vec4<f32>(
            textureSampleLevel(k0, ks, uv, 0.0).r,
            textureSampleLevel(k1, ks, uv, 0.0).r,
            textureSampleLevel(k2, ks, uv, 0.0).r,
            1.0);
        c = vec4<f32>(clamp(vec3<f32>(dot(p.mr, yuv), dot(p.mg, yuv), dot(p.mb, yuv)),
                            vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    } else if (p.mix.w == 2u) {
        let q = textureSampleLevel(k0, ks, uv, 0.0);
        let k = 1.0 / (q.b * (255.0 / 8.0) + 1.0);
        let co = (q.r - 128.0 / 255.0) * k;
        let cg = (q.g - 128.0 / 255.0) * k;
        c = vec4<f32>(clamp(vec3<f32>(q.a + co - cg, q.a + cg, q.a - co - cg),
                            vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    } else {
        c = clamp(textureSampleLevel(k0, ks, uv, 0.0), vec4<f32>(0.0), vec4<f32>(1.0));
    }
    if (p.mflags.w >= 0.5) {
        return c.a;
    }
    return dot(c.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * c.a;
}

// How much of the picture at `uv` the shape lets through: a signed distance
// in the picture's pixels (positive inside), feathered half in, half out.
fn shape_cover(uv: vec2<f32>, least: f32) -> f32 {
    let px = vec2<f32>(1.0 / p.fx1.z, 1.0 / p.fx1.w);
    let q = (uv - p.shape.xy) * px;
    let r = max(p.shape.zw * px, vec2<f32>(0.001));
    var d = 0.0;
    if (p.mix.y == 1u) {
        let e = abs(q) - r;
        d = -(length(max(e, vec2<f32>(0.0))) + min(max(e.x, e.y), 0.0));
    } else {
        let k = length(q / r);
        let g = length(q / (r * r));
        d = select((1.0 - k) * k / g, min(r.x, r.y), g < 0.000001);
    }
    // At least one pixel of the display soft, so a hard edge isn't jagged
    // (`least`: the picture's pixels in one of the display's).
    let f = max(p.mflags.x * min(px.x, px.y), least);
    let a = smoothstep(-0.5 * f, 0.5 * f, d);
    return select(a, 1.0 - a, p.mflags.y >= 0.5);
}

// Where on a wipe's travel (0 where it starts, 1 where it ends) the canvas
// point `c` is, and one of the display's pixels there in the same measure
// (`cpx`: the canvas's share one pixel spans, across and down).
fn wipe_place(c: vec2<f32>, cpx: vec2<f32>) -> vec2<f32> {
    let shape = u32(p.wipe.x + 0.5);
    let asp = max(p.wipe.w, 0.0001);
    let back = p.wdir.z >= 0.5;
    if (shape == 1u) {
        let k = abs(p.wdir.xy);
        let n = max(k.x + k.y, 1.0);
        let x = select(c.x, 1.0 - c.x, p.wdir.x < 0.0);
        let y = select(c.y, 1.0 - c.y, p.wdir.y < 0.0);
        return vec2<f32>((x * k.x + y * k.y) / n, (cpx.x * k.x + cpx.y * k.y) / n);
    }
    // In square measure: the canvas's height is 1.
    let q = (c - vec2<f32>(0.5)) * vec2<f32>(asp, 1.0);
    let px = length(cpx * vec2<f32>(asp, 1.0));
    if (shape == 2u) {
        let r = length(vec2<f32>(asp, 1.0) * 0.5);
        let d = length(q) / r;
        return vec2<f32>(select(d, 1.0 - d, back), px / r);
    }
    // From twelve o'clock, clockwise on the display (y is down); the very
    // middle (where atan2 is no angle) as twelve o'clock.
    var a = select(fract(atan2(q.x, -q.y) / 6.2831853 + 1.0), 0.0, length(q) < 0.000001);
    if (back) {
        a = 1.0 - a;
    }
    return vec2<f32>(a, min(px / (6.2831853 * max(length(q), 0.0001)), 1.0));
}

// How much of the layer a wipe that has gone `p.wipe.y` of its way lets
// through at canvas point `c`: none at 0, all at 1, the soft edge (at least a
// pixel) travelling from before the start to past the end. Inverted (what
// the wipe covers, `p.wdir.w`): all at 0, and taken off a pixel inside the
// soft edge's inner end, where the wipe is whole, so nothing under them both
// shows through the edge.
fn wipe_cover(c: vec2<f32>, cpx: vec2<f32>) -> f32 {
    let d = wipe_place(c, cpx);
    let f = max(p.wipe.z, d.y);
    let e = p.wipe.y * (1.0 + f);
    if (p.wdir.w >= 0.5) {
        return smoothstep(e - f - d.y, e - f, d.x);
    }
    return 1.0 - smoothstep(e - f, e, d.x);
}

// How much of the layer its masks let through here.
fn cover(in: VOut, least: f32, cpx: vec2<f32>) -> f32 {
    var m = 1.0;
    if (p.wipe.x > 0.5) {
        m = wipe_cover(in.canvas, cpx);
    }
    if (p.mix.y != 0u) {
        m = m * shape_cover(in.uv, least);
    }
    if (p.mix.z != 0u) {
        var v = 0.0;
        if (p.mix.z == 1u) {
            v = mask_at(in.uv);
        } else if (p.mix.z == 2u) {
            let src = vec3<f32>(in.canvas, 1.0);
            let c = vec2<f32>(dot(p.mm0.xyz, src), dot(p.mm1.xyz, src));
            if (all(c >= vec2<f32>(0.0)) && all(c <= vec2<f32>(1.0))) {
                v = mask_at(mix(p.muvr.xy, p.muvr.zw, c)) * p.mm0.w;
            }
        }
        m = m * select(v, 1.0 - v, p.mflags.z >= 0.5);
        // A mask file not read yet: nothing, inverted or not.
        if (p.mix.z == 4u) {
            m = 0.0;
        }
    }
    return m;
}

// The blend modes that mix by alpha: what the cue's colour `s` makes of
// what is under it, `u` (W3C Compositing's formulas).
fn blended(s: vec3<f32>, u: vec3<f32>) -> vec3<f32> {
    switch p.mix.x {
        case 3u: { return s * u; }
        case 4u: { return s + u - s * u; }
        case 5u: {
            return select(1.0 - 2.0 * (1.0 - s) * (1.0 - u), 2.0 * s * u, u <= vec3<f32>(0.5));
        }
        case 6u: { return max(s, u); }
        case 7u: { return min(s, u); }
        case 8u: { return abs(s - u); }
        default: { return s; }
    }
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // How many of the picture's pixels one of the display's spans (taken
    // first, where every fragment of the quad still runs).
    let least = max(max(fwidth(in.uv.x) / p.fx1.z, fwidth(in.uv.y) / p.fx1.w), 0.001);
    let cpx = max(fwidth(in.canvas), vec2<f32>(0.000001));
    let o = shade(in);
    let a = o.a * cover(in, least, cpx);
    if (p.mix.x == 0u) {
        return vec4<f32>(o.rgb * a, a);
    }
    let d = textureLoad(under, vec2<i32>(floor(in.pos.xy)), 0);
    // Nothing of it here: what is under it, as it was (light past white
    // included).
    if (a <= 0.0) {
        return d;
    }
    let s = clamp(o.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let u = clamp(d.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    var rgb = u;
    if (p.mix.x == 1u) {
        rgb = u + s * a;
    } else if (p.mix.x == 2u) {
        rgb = u - s * a;
    } else {
        rgb = mix(u, blended(s, u), a);
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), a + d.a * (1.0 - a));
}
"#
    };
}

/// The compositor's shader with the blend and mask fragment stage.
pub const MIX_SHADER: &str = concat!(crate::gpu::shader_head!(), mix_tail!());

/// Copies a picture to the target, pixel for pixel.
pub(crate) const BLIT_SHADER: &str = r#"
@group(0) @binding(0) var pic: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(pic, vec2<i32>(floor(pos.xy)), 0);
}
"#;

/// What is under a blended layer, in the CPU's sums: `s` the layer's colour
/// (not multiplied by its alpha), `a` its alpha (opacity, fades and masks
/// in it), `u` what is under it. The shader's `fs` does the same.
#[cfg(test)]
pub fn reference(mode: BlendMode, s: [f32; 3], a: f32, u: [f32; 3]) -> [f32; 3] {
    let s = s.map(|v| v.clamp(0.0, 1.0));
    let u = u.map(|v| v.clamp(0.0, 1.0));
    let mut out = [0.0; 3];
    for i in 0..3 {
        let (s, u) = (s[i], u[i]);
        let v = match mode.here() {
            BlendMode::Normal | BlendMode::Other(_) => s * a + u * (1.0 - a),
            BlendMode::Add => u + s * a,
            BlendMode::Subtract => u - s * a,
            m => {
                let b = match m {
                    BlendMode::Multiply => s * u,
                    BlendMode::Screen => s + u - s * u,
                    BlendMode::Overlay => {
                        if u <= 0.5 {
                            2.0 * s * u
                        } else {
                            1.0 - 2.0 * (1.0 - s) * (1.0 - u)
                        }
                    }
                    BlendMode::Lighten => s.max(u),
                    BlendMode::Darken => s.min(u),
                    BlendMode::Difference => (s - u).abs(),
                    _ => s,
                };
                u + (b - u) * a
            }
        };
        out[i] = v.clamp(0.0, 1.0);
    }
    out
}

/// How much a shape mask lets through at `uv` of a `size`-pixel picture, in
/// the CPU's sums (the shader's `shape_cover`).
#[cfg(test)]
pub fn shape_reference(shape: &MaskShape, size: (u32, u32), uv: [f32; 2]) -> f32 {
    let u = MixUniform::of(
        &LayerMix {
            shape: Some(shape.clone()),
            ..Default::default()
        },
        size,
    );
    if u.mix[1] == 0 {
        return 1.0;
    }
    let px = [size.0.max(1) as f32, size.1.max(1) as f32];
    let q = [(uv[0] - u.shape[0]) * px[0], (uv[1] - u.shape[1]) * px[1]];
    let r = [
        (u.shape[2] * px[0]).max(0.001),
        (u.shape[3] * px[1]).max(0.001),
    ];
    let d = if u.mix[1] == 1 {
        let e = [q[0].abs() - r[0], q[1].abs() - r[1]];
        let out = (e[0].max(0.0).powi(2) + e[1].max(0.0).powi(2)).sqrt();
        -(out + e[0].max(e[1]).min(0.0))
    } else {
        let k = ((q[0] / r[0]).powi(2) + (q[1] / r[1]).powi(2)).sqrt();
        let g = ((q[0] / (r[0] * r[0])).powi(2) + (q[1] / (r[1] * r[1])).powi(2)).sqrt();
        if g < 0.000001 {
            r[0].min(r[1])
        } else {
            (1.0 - k) * k / g
        }
    };
    let f = (u.mflags[0] * px[0].min(px[1])).max(1.0);
    let t = ((d + 0.5 * f) / f).clamp(0.0, 1.0);
    let a = t * t * (3.0 - 2.0 * t);
    if shape.invert { 1.0 - a } else { a }
}

/// How much of a layer a wipe lets through at canvas point `c` (0..1) of a
/// `canvas`-pixel display, in the CPU's sums (the shader's `wipe_cover`).
#[cfg(test)]
pub fn wipe_reference(w: &WipeAt, canvas: (u32, u32), c: [f32; 2]) -> f32 {
    let [row, dir] = wipe_rows(w, canvas);
    let cpx = [1.0 / canvas.0.max(1) as f32, 1.0 / canvas.1.max(1) as f32];
    let asp = row[3].max(0.0001);
    let back = dir[2] >= 0.5;
    let len = |x: f32, y: f32| (x * x + y * y).sqrt();
    let (d, px) = match row[0] as u32 {
        1 => {
            let k = [dir[0].abs(), dir[1].abs()];
            let n = (k[0] + k[1]).max(1.0);
            let x = if dir[0] < 0.0 { 1.0 - c[0] } else { c[0] };
            let y = if dir[1] < 0.0 { 1.0 - c[1] } else { c[1] };
            (
                (x * k[0] + y * k[1]) / n,
                (cpx[0] * k[0] + cpx[1] * k[1]) / n,
            )
        }
        shape => {
            let q = [(c[0] - 0.5) * asp, c[1] - 0.5];
            let px = len(cpx[0] * asp, cpx[1]);
            if shape == 2 {
                let r = len(asp * 0.5, 0.5);
                let d = len(q[0], q[1]) / r;
                (if back { 1.0 - d } else { d }, px / r)
            } else {
                let tau = std::f32::consts::TAU;
                let a = if len(q[0], q[1]) < 0.000001 {
                    0.0
                } else {
                    (q[0].atan2(-q[1]) / tau + 1.0).fract()
                };
                let a = if back { 1.0 - a } else { a };
                (a, (px / (tau * len(q[0], q[1]).max(0.0001))).min(1.0))
            }
        }
    };
    let f = row[2].max(px);
    let e = row[1] * (1.0 + f);
    let smooth = |lo: f32, hi: f32, x: f32| {
        let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    if dir[3] >= 0.5 {
        return smooth(e - f - px, e - f, d);
    }
    1.0 - smooth(e - f, e, d)
}

/// Which pipeline a layer is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Pipe {
    /// Masks only: premultiplied over what is there.
    Over,
    /// A blend mode: reads what is under it, writes the result.
    Read,
    /// The scratch picture onto the target.
    Blit,
}

/// The scratch pictures a slot's blended frames are drawn in: the picture
/// (drawn into, copied from, blitted) and the copy a blended layer reads.
struct Scratch {
    size: (u32, u32),
    picture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The picture, for the blit.
    picture_group: wgpu::BindGroup,
    copy: wgpu::Texture,
    /// The copy, for the read pipeline.
    copy_group: wgpu::BindGroup,
    used: Mutex<Instant>,
}

/// A scratch picture's slot (by index), format and size.
type ScratchKey = (usize, wgpu::TextureFormat, (u32, u32));

/// How many sizes of scratch pictures a slot keeps at one format (the 3D
/// stage's feeds take turns at two or more).
const SIZES_KEPT: usize = 2;

/// Let go of a slot's scratch pictures not used for this long.
const KEEP_UNUSED: Duration = Duration::from_secs(10);

/// The blend and mask pipelines and what they draw with: one per device
/// (`gpu::Compositor::mix`). The layouts are made with the compositor; the
/// shader, pipelines and scratch pictures only when first needed, so a show
/// with no blended or masked cue makes none of them.
pub struct MixKit {
    device: wgpu::Device,
    /// Group 1: the mask picture's texture planes and sampler.
    pub(crate) mask_layout: wgpu::BindGroupLayout,
    /// Group 2 (and the blit's group 0): one texture read by `textureLoad`.
    under_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    blit_layout: wgpu::PipelineLayout,
    no_mask: wgpu::BindGroup,
    nothing_under: wgpu::BindGroup,
    module: OnceLock<wgpu::ShaderModule>,
    blit_module: OnceLock<wgpu::ShaderModule>,
    pipelines: Mutex<HashMap<(wgpu::TextureFormat, Pipe), wgpu::RenderPipeline>>,
    /// By slot, format and size: one slot may draw two sizes in turn (the
    /// 3D stage's feeds share `Slot::Stage`), and each keeps its own.
    scratch: Mutex<HashMap<ScratchKey, Arc<Scratch>>>,
    /// The formats the compositor draws in here (`Compositor::pipeline`).
    formats: Mutex<Vec<wgpu::TextureFormat>>,
    /// A warm-up is under way (`warm`).
    warming: std::sync::atomic::AtomicBool,
    /// How many are kept (read without the lock: the plain path lets go of
    /// them once unused, `let_go`).
    kept: std::sync::atomic::AtomicUsize,
    /// How many have been made (tests).
    #[cfg(test)]
    scratches_made: std::sync::atomic::AtomicUsize,
}

impl MixKit {
    pub(crate) fn new(
        device: &wgpu::Device,
        layer_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        dummy: &wgpu::TextureView,
    ) -> MixKit {
        let tex_entry = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let mask_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer mask"),
            entries: &[
                tex_entry(0, true),
                tex_entry(1, true),
                tex_entry(2, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let under_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("under a layer"),
            entries: &[tex_entry(0, false)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer mix"),
            bind_group_layouts: &[Some(layer_layout), Some(&mask_layout), Some(&under_layout)],
            immediate_size: 0,
        });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer mix blit"),
            bind_group_layouts: &[Some(&under_layout)],
            immediate_size: 0,
        });
        let no_mask = mask_group(device, &mask_layout, sampler, [dummy, dummy, dummy]);
        let nothing_under = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nothing under"),
            layout: &under_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(dummy),
            }],
        });
        MixKit {
            device: device.clone(),
            mask_layout,
            under_layout,
            layout,
            blit_layout,
            no_mask,
            nothing_under,
            module: OnceLock::new(),
            blit_module: OnceLock::new(),
            pipelines: Mutex::new(HashMap::new()),
            scratch: Mutex::new(HashMap::new()),
            kept: Default::default(),
            formats: Mutex::new(Vec::new()),
            warming: Default::default(),
            #[cfg(test)]
            scratches_made: Default::default(),
        }
    }

    /// How many pipelines and scratch pictures it has made (for the tests:
    /// none while nothing is blended or masked).
    #[cfg(test)]
    pub fn made(&self) -> (usize, usize) {
        let p = self.pipelines.lock().map(|p| p.len()).unwrap_or(0);
        let s = self.scratch.lock().map(|s| s.len()).unwrap_or(0);
        (p, s)
    }

    /// Note a format the compositor draws in.
    pub(crate) fn note_format(&self, format: wgpu::TextureFormat) {
        let mut f = self.formats.lock().unwrap_or_else(|e| e.into_inner());
        if !f.contains(&format) {
            f.push(format);
        }
    }

    /// Whether some format drawn in lacks its blend and mask pipelines (and
    /// no warm-up is under way).
    pub fn needs_warming(&self) -> bool {
        if self.warming.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let formats = self
            .formats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let made = self.pipelines.lock().unwrap_or_else(|e| e.into_inner());
        formats.iter().any(|f| {
            [Pipe::Over, Pipe::Read, Pipe::Blit]
                .iter()
                .any(|p| !made.contains_key(&(*f, *p)))
        })
    }

    /// Make the blend and mask pipelines for every format drawn in, off the
    /// frame path (a thread of the app's, when the show has a blended or
    /// masked cue): the first such frame then compiles nothing.
    pub fn warm(&self) {
        if self.warming.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        // Let go of `warming` however this ends (a panic making one too).
        struct Done<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        let _done = Done(&self.warming);
        let formats = self
            .formats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for f in formats {
            for p in [Pipe::Over, Pipe::Read, Pipe::Blit] {
                self.pipeline(f, p);
            }
        }
    }

    fn pipeline(&self, format: wgpu::TextureFormat, pipe: Pipe) -> wgpu::RenderPipeline {
        // Made outside the lock: a thread that finds one made goes on at
        // once while another is compiled.
        if let Some(p) = self
            .pipelines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(format, pipe))
        {
            return p.clone();
        }
        let (module, layout, blend, label) = match pipe {
            Pipe::Blit => (
                self.blit_module.get_or_init(|| {
                    self.device
                        .create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("layer mix blit"),
                            source: wgpu::ShaderSource::Wgsl(BLIT_SHADER.into()),
                        })
                }),
                &self.blit_layout,
                None,
                "layer mix blit",
            ),
            Pipe::Over | Pipe::Read => (
                self.module.get_or_init(|| {
                    self.device
                        .create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("compositor with blend modes and masks"),
                            source: wgpu::ShaderSource::Wgsl(MIX_SHADER.into()),
                        })
                }),
                &self.layout,
                (pipe == Pipe::Over).then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                if pipe == Pipe::Over {
                    "compositor, masked"
                } else {
                    "compositor, blended"
                },
            ),
        };
        let p = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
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
                    module,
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
            });
        self.pipelines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry((format, pipe))
            .or_insert(p)
            .clone()
    }

    /// `slot`'s scratch pictures for a target of `size` and `format` (kept;
    /// made again at a new size). Those not used lately are let go.
    fn scratch(&self, slot: Slot, format: wgpu::TextureFormat, size: (u32, u32)) -> Arc<Scratch> {
        let now = Instant::now();
        let mut kept = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, s| {
            let used = *s.used.lock().unwrap_or_else(|e| e.into_inner());
            now.saturating_duration_since(used) < KEEP_UNUSED
        });
        let key = (slot.index(), format, size);
        if let Some(s) = kept.get(&key) {
            *s.used.lock().unwrap_or_else(|e| e.into_inner()) = now;
            return s.clone();
        }
        // At most `SIZES_KEPT` sizes a slot and format (a preview being
        // resized draws a new size each frame): the least lately used goes.
        let same = |k: &ScratchKey| k.0 == key.0 && k.1 == key.1;
        while kept.keys().filter(|k| same(k)).count() >= SIZES_KEPT {
            let oldest = kept
                .iter()
                .filter(|(k, _)| same(k))
                .min_by_key(|(_, s)| *s.used.lock().unwrap_or_else(|e| e.into_inner()))
                .map(|(k, _)| *k);
            match oldest {
                Some(k) => kept.remove(&k),
                None => break,
            };
        }
        let texture = |label, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0.max(1),
                    height: size.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let picture = texture(
            "blended picture",
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let copy = texture(
            "under a blended layer",
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let view = picture.create_view(&Default::default());
        let group = |t: &wgpu::Texture| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("under a layer"),
                layout: &self.under_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &t.create_view(&Default::default()),
                    ),
                }],
            })
        };
        let s = Arc::new(Scratch {
            size,
            picture_group: group(&picture),
            copy_group: group(&copy),
            picture,
            view,
            copy,
            used: Mutex::new(now),
        });
        kept.insert(key, s.clone());
        self.kept
            .store(kept.len(), std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        self.scratches_made
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        s
    }

    /// Let go of scratch pictures not used for `KEEP_UNUSED` (from the
    /// plain path: nothing to do, and no lock, once none are kept).
    fn let_go(&self) {
        if self.kept.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            return;
        }
        let now = Instant::now();
        let mut kept = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, s| {
            let used = *s.used.lock().unwrap_or_else(|e| e.into_inner());
            now.saturating_duration_since(used) < KEEP_UNUSED
        });
        self.kept
            .store(kept.len(), std::sync::atomic::Ordering::Relaxed);
    }

    /// How many scratch pictures have been made (tests).
    #[cfg(test)]
    pub fn scratches_made(&self) -> usize {
        self.scratches_made
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Record `layers` (bottom to top, those with no opacity already left
    /// out) drawn for `slot` over black into `target`, then `after` in the
    /// last pass (the edge blend). With no blended layer: one pass, and with
    /// no masked one either, exactly the commands of before (`plain` set once,
    /// each layer drawn).
    pub fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        plain: &wgpu::RenderPipeline,
        slot: Slot,
        target: &wgpu::TextureView,
        layers: &[&DrawLayer],
        after: impl FnOnce(&mut wgpu::RenderPass<'_>),
    ) {
        let format = target.texture().format();
        let reading: Vec<usize> = layers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.mix.reads_under())
            .map(|(i, _)| i)
            .collect();
        let Some(&last) = reading.last() else {
            self.let_go();
            let mut pass = begin(encoder, target, true, "composite");
            pass.set_pipeline(plain);
            self.draw_from(&mut pass, plain, format, slot, layers, Some(true));
            after(&mut pass);
            return;
        };
        let size = target.texture().size();
        let scratch = self.scratch(slot, format, (size.width, size.height));
        {
            let mut pass = begin(encoder, &scratch.view, true, "composite, under a blend");
            self.draw_run(&mut pass, plain, format, slot, &layers[..reading[0]]);
        }
        for (n, &i) in reading.iter().enumerate() {
            encoder.copy_texture_to_texture(
                scratch.picture.as_image_copy(),
                scratch.copy.as_image_copy(),
                wgpu::Extent3d {
                    width: scratch.size.0.max(1),
                    height: scratch.size.1.max(1),
                    depth_or_array_layers: 1,
                },
            );
            let mut pass = begin(encoder, &scratch.view, false, "composite, a blended layer");
            let l = layers[i];
            pass.set_pipeline(&self.pipeline(format, Pipe::Read));
            pass.set_bind_group(1, self.mask_group(l), &[]);
            pass.set_bind_group(2, &scratch.copy_group, &[]);
            l.texture.draw(slot, &mut pass);
            let to = reading.get(n + 1).copied().unwrap_or(last + 1);
            self.draw_run(&mut pass, plain, format, slot, &layers[i + 1..to]);
        }
        let mut pass = begin(encoder, target, true, "composite, blended");
        pass.set_pipeline(&self.pipeline(format, Pipe::Blit));
        pass.set_bind_group(0, &scratch.picture_group, &[]);
        pass.draw(0..3, 0..1);
        self.draw_run(&mut pass, plain, format, slot, &layers[last + 1..]);
        after(&mut pass);
    }

    /// Draw layers that read nothing under them into `pass`: plain ones with
    /// `plain`, masked ones with the over pipeline; each pipeline set only
    /// when it changes.
    fn draw_run(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        plain: &wgpu::RenderPipeline,
        format: wgpu::TextureFormat,
        slot: Slot,
        layers: &[&DrawLayer],
    ) {
        self.draw_from(pass, plain, format, slot, layers, None);
    }

    /// `draw_run` with the pipeline already set on `pass` (`Some(true)`:
    /// the plain one).
    fn draw_from(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        plain: &wgpu::RenderPipeline,
        format: wgpu::TextureFormat,
        slot: Slot,
        layers: &[&DrawLayer],
        mut set: Option<bool>,
    ) {
        let mut over: Option<wgpu::RenderPipeline> = None;
        for l in layers {
            if l.mix.is_plain() {
                if set != Some(true) {
                    pass.set_pipeline(plain);
                    set = Some(true);
                }
            } else {
                if set != Some(false) {
                    let p = over.get_or_insert_with(|| self.pipeline(format, Pipe::Over));
                    pass.set_pipeline(p);
                    pass.set_bind_group(2, &self.nothing_under, &[]);
                    set = Some(false);
                }
                pass.set_bind_group(1, self.mask_group(l), &[]);
            }
            l.texture.draw(slot, pass);
        }
    }

    fn mask_group<'a>(&'a self, l: &'a DrawLayer) -> &'a wgpu::BindGroup {
        match l.mix.mask_texture() {
            Some(t) => t.mask_group(&self.mask_layout),
            None => &self.no_mask,
        }
    }
}

/// A mask picture's bind group (group 1) of `planes`.
pub(crate) fn mask_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    planes: [&wgpu::TextureView; 3],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("layer mask"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(planes[0]),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(planes[1]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(planes[2]),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    clear: bool,
    label: &str,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if clear {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

#[cfg(test)]
#[path = "layer_mix_tests.rs"]
mod tests;
