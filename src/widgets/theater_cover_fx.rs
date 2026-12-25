//! DeepGlow + Blur In/Out + Cover Wave shader widget for the Theater Mode album cover.
//!
//! Renders the cover art with a true After-Effects "Deep Glow" (Plugin Everything
//! style): a black-padded, Gaussian-blurred 96×96 glow texture sampled through
//! wide concentric Vogel rings with inverse-square falloff — a creamy, physically
//! inspired bloom that radiates organically from the cover's bright areas with
//! zero stretched border streaks. A real GPU Gaussian/Vogel blur fades the cover
//! itself in/out synchronised with `reveal: f32` (0.0..=1.0).
//!
//! The shader layer is **full-window** (`Length::Fill` × `Length::Fill`): the
//! cover center is passed in logical window pixels (`cover_cx`/`cover_cy`) so the
//! rounded-box SDF, cover UVs and glow sampling are computed in exact window
//! space — never viewport-clipped at negative Y and never stretched vertically
//! the way the old fixed-size `OverflowPin` box was whenever
//! `cover_side + glow_pad * 2 > window.height`.
//!
//! On track switch a Radiant Lyrics-style Cover Wave transition (ported from
//! RL's `art-wave.ts`) animates between the previous and new cover: a randomized
//! diagonal liquid wave (seed = `swap.z`, re-rolled per track switch) with an
//! extended off-screen sweep (`mix(-0.60, 1.60, eased_mix)`) so there is no
//! abrupt pop at the edges, plus a mirrored-UV ripple field and a glowing wave
//! crest that also washes across the DeepGlow halo.

use iced::{
    Length, Rectangle, Widget as _, mouse, wgpu,
    widget::shader::{self, Viewport},
};

/// Seconds the cover-swap transition takes.
const COVER_SWAP_DURATION: f32 = 1.95;

/// Per-widget swap animation state, owned by iced's shader tree.
#[derive(Default)]
pub(crate) struct CoverFxState {
    last_key: Option<String>,
    last_key_change: Option<std::time::Instant>,
    last_snap_epoch: u64,
}

/// The uniform buffer handed to the WGSL shader each frame.
///
/// 5 × `vec4<f32>` = 80 bytes. Field order and names are mirrored exactly in the
/// WGSL `struct CoverFxUniform` and pinned by `cover_fx_uniform_matches_wgsl_layout`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CoverFxUniform {
    /// [viewport_w, viewport_h, cover_cx, cover_cy] — exact logical window pixels.
    viewport: [f32; 4],
    /// [cover_side, glow_pad, reveal, corner_radius]
    geom: [f32; 4],
    /// [has_texture, decode_srgb, beat_level, 0.0]
    flags: [f32; 4],
    /// [swap_mix (0..1), swap_clock (secs), swap_seed, has_old_texture]
    swap: [f32; 4],
    /// Fallback ambient glow tint & wave crest hue.
    fallback_glow: [f32; 4],
}

const WGSL: &str = r#"
struct CoverFxUniform {
    viewport: vec4<f32>,
    geom: vec4<f32>,
    flags: vec4<f32>,
    swap: vec4<f32>,
    fallback_glow: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: CoverFxUniform;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var cover_tex: texture_2d<f32>;
@group(0) @binding(3) var glow_tex: texture_2d<f32>;
@group(0) @binding(4) var old_cover_tex: texture_2d<f32>;
@group(0) @binding(5) var old_glow_tex: texture_2d<f32>;

const GOLDEN_ANGLE: f32 = 2.39996323;

fn sd_rounded_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let d: vec2<f32> = abs(p) - half + vec2<f32>(r);
    let outside: f32 = length(max(d, vec2<f32>(0.0))) - r;
    let inside: f32 = min(max(d.x, d.y), 0.0);
    return outside + inside;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(c, vec3<f32>(2.2));
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    // Full-screen triangle: no vertex buffer needed.
    let pos: array<vec2<f32>, 3> = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    let p: vec2<f32> = pos[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    // Top-left (0, 0) to bottom-right (1, 1) across the widget viewport.
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

// --- Cover Wave helpers (ported from RL's art-wave.ts) -----------------------

fn rnd2(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i: vec2<f32> = floor(p);
    let f: vec2<f32> = fract(p);
    let a: f32 = rnd2(i);
    let b: f32 = rnd2(i + vec2<f32>(1.0, 0.0));
    let c: f32 = rnd2(i + vec2<f32>(0.0, 1.0));
    let d: f32 = rnd2(i + vec2<f32>(1.0, 1.0));
    let u: vec2<f32> = f * f * (vec2<f32>(3.0) - vec2<f32>(2.0) * f);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn octaves(p: vec2<f32>) -> f32 {
    var value: f32 = 0.0;
    var amplitude: f32 = 0.5;
    var frequency: f32 = 1.0;
    for (var i: i32 = 0; i < 4; i = i + 1) {
        value = value + amplitude * vnoise(p * frequency);
        frequency = frequency * 2.0;
        amplitude = amplitude * 0.5;
    }
    return value;
}

/// Mirror UVs at the 0..1 edges so ripples never smear into clamp-to-edge
/// tiling: equivalent to GLSL `1.0 - abs(1.0 - mod(uv, 2.0))`.
fn mirror_uv(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(1.0) - abs(vec2<f32>(1.0) - (uv - vec2<f32>(2.0) * floor(uv * vec2<f32>(0.5))));
}

fn sample_new(uv: vec2<f32>) -> vec3<f32> {
    let muv: vec2<f32> = mirror_uv(uv);
    return textureSampleLevel(cover_tex, samp, clamp(muv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
}

fn sample_old(uv: vec2<f32>) -> vec3<f32> {
    let muv: vec2<f32> = mirror_uv(uv);
    return textureSampleLevel(old_cover_tex, samp, clamp(muv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv: vec2<f32> = in.uv;
    // Exact logical window pixels — NEVER stretched: the widget is Fill×Fill.
    let px: vec2<f32> = uv * u.viewport.xy;
    let center: vec2<f32> = u.viewport.zw;
    let beat: f32 = clamp(u.flags.z, 0.0, 1.0);
    // Light Cover Beat pulse (~2.6% swell on kick, subtle and musical).
    let beat_scale: f32 = 1.0 + beat * 0.026;
    let scaled_side: f32 = max(u.geom.x, 1.0) * beat_scale;
    let half: vec2<f32> = vec2<f32>(scaled_side * 0.5);
    let sdf: f32 = sd_rounded_box(px - center, half, u.geom.w * beat_scale);
    let cuv: vec2<f32> = (px - (center - half)) / scaled_side;
    let reveal: f32 = clamp(u.geom.z, 0.0, 1.0);
    let has_texture: f32 = u.flags.x;
    let has_old_texture: f32 = u.swap.w;

    // --- Layer 1: True AE Deep Glow (Plugin Everything style) under/around the cover ---
    // Soft inverse-square distance falloff from the cover rect.
    let d_norm: f32 = max(sdf, 0.0) / max(u.geom.y, 1.0);
    let inv_sq: f32 = (1.0 / (1.0 + d_norm * d_norm * 5.5)) * smoothstep(1.0, 0.05, d_norm);
    // The 48×48 cover sits centered in the black-padded, blurred 96×96 glow
    // texture, i.e. in [0.25..0.75]; map cuv ∈ [-0.5..1.5] onto glow_tex [0..1].
    let guv: vec2<f32> = cuv * 0.5 + vec2<f32>(0.25);
    let lin: f32 = clamp(u.swap.x, 0.0, 1.0);
    let eased_mix: f32 = lin * lin * (3.0 - 2.0 * lin);
    let swap_busy: f32 = step(0.002, eased_mix) * step(eased_mix, 0.998) * u.swap.w;

    // Randomized wave path + extended off-screen sweep (reused by Layer 2 and
    // the DeepGlow halo below): seed re-rolled per track switch from the key
    // hash + swap counter so even repeating albums get a fresh path.
    let wclock: f32 = u.swap.y;
    let seed: f32 = u.swap.z;
    let angle_hash: f32 = fract(sin(seed * 12.9898 + 78.233) * 43758.5453);
    let flip: f32 = select(1.0, -1.0, u.flags.w < 0.0);
    let ang: f32 = (angle_hash - 0.5) * 0.96;
    let dir: vec2<f32> = vec2<f32>(cos(ang) * flip, sin(ang));
    let perp: vec2<f32> = vec2<f32>(-dir.y, dir.x);
    let proj: f32 = dot(cuv - vec2<f32>(0.5), dir) + 0.5;
    let freq: f32 = 5.5 + fract(seed * 3.17) * 3.0;
    let along: f32 = dot(cuv, perp);
    let warp_p: vec2<f32> = cuv * vec2<f32>(2.4) + vec2<f32>(seed * 0.37, wclock * 0.14);
    let fold_broad: f32 = (octaves(warp_p) - 0.46) * 0.36;
    let fold_fine: f32 = (octaves(cuv * vec2<f32>(6.0) + vec2<f32>(fold_broad * 1.8, -wclock * 0.22) + vec2<f32>(seed * 0.19)) - 0.46) * 0.14;
    let wave_bend: f32 = sin(along * freq + wclock * 1.35 + seed) * 0.085;
    let w: f32 = proj + wave_bend + fold_broad + fold_fine;
    let gap: f32 = w - mix(-0.60, 1.60, eased_mix);
    let env: f32 = smoothstep(0.0, 0.10, eased_mix) * smoothstep(1.0, 0.90, eased_mix);

    var glow_col: vec3<f32>;
    if (has_texture > 0.5) {
        // 3 wide concentric Vogel rings (16 taps total) in glow_tex space:
        // radii 0.04 / 0.11 / 0.21, each ring inverse-square weighted, taps
        // outside [0, 1] contribute vec3(0.0) — no clamped border streaks.
        var acc: vec3<f32> = vec3<f32>(0.0);
        var w_sum: f32 = 0.0;
        let radii: array<f32, 3> = array<f32, 3>(0.04, 0.11, 0.21);
        let taps: array<u32, 3> = array<u32, 3>(5u, 6u, 5u);
        for (var ring: u32 = 0u; ring < 3u; ring = ring + 1u) {
            let r: f32 = radii[ring];
            let inv: f32 = 1.0 / (1.0 + 18.0 * r * r);
            for (var i: u32 = 0u; i < taps[ring]; i = i + 1u) {
                let angle: f32 = f32(i) * GOLDEN_ANGLE;
                let tap_uv: vec2<f32> = guv + vec2<f32>(cos(angle), sin(angle)) * r;
                var tap_col: vec3<f32>;
                if (any(tap_uv < vec2<f32>(0.0)) || any(tap_uv > vec2<f32>(1.0))) {
                    tap_col = vec3<f32>(0.0);
                } else if (swap_busy > 0.5 && has_old_texture > 0.5) {
                    let old_tap: vec3<f32> = textureSampleLevel(old_glow_tex, samp, tap_uv, 0.0).rgb;
                    let new_tap: vec3<f32> = textureSampleLevel(glow_tex, samp, tap_uv, 0.0).rgb;
                    tap_col = mix(old_tap, new_tap, eased_mix);
                } else if (has_old_texture > 0.5 && eased_mix < 0.002) {
                    tap_col = textureSampleLevel(old_glow_tex, samp, tap_uv, 0.0).rgb;
                } else {
                    tap_col = textureSampleLevel(glow_tex, samp, tap_uv, 0.0).rgb;
                }
                acc = acc + tap_col * inv;
                w_sum = w_sum + inv;
            }
        }
        glow_col = acc / max(w_sum, 0.0001);
    } else {
        glow_col = u.fallback_glow.rgb;
    }
    // AE Deep Glow: gentle luminance boost, reactive exposure boost on kick,
    // soft filmic shoulder so the cover's bright areas cast a wide, dreamy,
    // super-soft atmospheric bloom that swells with the beat.
    let lum: f32 = dot(glow_col, vec3<f32>(0.2126, 0.7152, 0.0722));
    glow_col = glow_col + lum * 0.28;
    let glow_exposure: f32 = 1.48 + beat * 0.72;
    glow_col = (glow_col * glow_exposure) / (vec3<f32>(1.0) + glow_col * 0.36);
    let glow_alpha: f32 = clamp(inv_sq * smoothstep(0.0, 0.85, reveal) * (0.76 + beat * 0.18), 0.0, 1.0);

    // --- Layer 2: Cover with real GPU Blur In / Blur Out + Cover Wave swap ---
    let blur_t: f32 = pow(1.0 - reveal, 1.5);
    let blur_radius: f32 = blur_t * 0.13;
    let aa: f32 = 1.0 + blur_t * 14.0;
    let cover_mask: f32 = 1.0 - smoothstep(-aa * 0.5, aa * 0.5, sdf);
    let cover_alpha: f32 = smoothstep(0.0, 0.78, reveal) * cover_mask;

    var cover_col: vec3<f32> = vec3<f32>(0.0);
    if (has_texture > 0.5 && cover_alpha > 0.001) {
        if (blur_radius >= 0.0005) {
            // 24-tap Vogel spiral with Gaussian weights (F11 enter/exit blur).
            var acc: vec3<f32> = vec3<f32>(0.0);
            var w_sum: f32 = 0.0;
            for (var i: u32 = 0u; i < 24u; i = i + 1u) {
                let r: f32 = sqrt((f32(i) + 0.5) / 24.0) * blur_radius;
                let angle: f32 = f32(i) * GOLDEN_ANGLE;
                let tap_uv: vec2<f32> = cuv + vec2<f32>(cos(angle), sin(angle)) * r;
                let w: f32 = exp(-2.2 * (r / blur_radius) * (r / blur_radius));
                acc = acc + textureSampleLevel(cover_tex, samp, clamp(tap_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * w;
                w_sum = w_sum + w;
            }
            cover_col = acc / max(w_sum, 0.0001);
        } else {
            if (has_old_texture > 0.5 && eased_mix < 0.002) {
                // 3-way branch: hold the old cover until the wave genuinely starts.
                cover_col = textureSampleLevel(old_cover_tex, samp, clamp(cuv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
            } else if (swap_busy > 0.5) {
                // --- Silky fabric-pull tension & gentle undulating fold shading ---
                let side: f32 = smoothstep(-0.055, 0.055, gap);
                let bulge: f32 = exp(-abs(gap) * 6.0);
                let ripple: f32 = sin(gap * 34.0 - wclock * 3.0) * exp(-abs(gap) * 4.8);
                let shove: vec2<f32> = (dir * (bulge * 0.085 + ripple * 0.022) + perp * (fold_fine * bulge * 0.30)) * env;
                var shade: vec3<f32> = mix(
                    sample_new(cuv - shove),
                    sample_old(cuv + shove),
                    side,
                );
                shade = shade * (1.0 + ripple * 0.14 * env);
                let tear_tex: f32 = 0.72 + 0.55 * octaves(cuv * vec2<f32>(9.0) + vec2<f32>(wclock * 0.3, seed));
                let seam_white: f32 = (exp(-abs(gap) * 16.0) * 0.95 + exp(-abs(gap) * 5.5) * 0.38) * env * clamp(tear_tex, 0.6, 1.25);
                let white_crest: vec3<f32> = mix(u.fallback_glow.rgb, vec3<f32>(1.0), 0.88);
                shade = mix(shade, white_crest, clamp(seam_white, 0.0, 0.96));
                cover_col = shade;
            } else {
                // Steady sharp cover.
                cover_col = textureSampleLevel(cover_tex, samp, clamp(cuv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
            }
        }
    }

    // Premultiplied-safe over blending.
    let out_a: f32 = cover_alpha + glow_alpha * (1.0 - cover_alpha);
    let out_rgb: vec3<f32> = (cover_col * cover_alpha + glow_col * glow_alpha * (1.0 - cover_alpha)) / max(out_a, 0.0001);

    // Optional sRGB decode to linear.
    if (u.flags.y > 0.5) {
        return vec4<f32>(srgb_to_linear(out_rgb), out_a);
    }
    return vec4<f32>(out_rgb, out_a);
}
"#;

struct TheaterCoverFxProgram {
    handle: Option<iced::widget::image::Handle>,
    cover_key: Option<String>,
    cover_cx: f32,
    cover_cy: f32,
    cover_side: f32,
    glow_pad: f32,
    reveal: f32,
    beat_level: f32,
    wave_flip: f32,
    corner_radius: f32,
    fallback_glow_color: [f32; 4],
    allow_swap: bool,
    snap_epoch: u64,
}

impl<Message> shader::Program<Message> for TheaterCoverFxProgram {
    type State = CoverFxState;
    type Primitive = TheaterCoverFxPrimitive;

    fn update(
        &self,
        state: &mut CoverFxState,
        event: &iced::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        // Trigger redraws while the Cover Wave is still running — unless the
        // window is hidden/reopening after a focus change, in which case we
        // snap immediately instead of playing a stale swap animation.
        let snap = !self.allow_swap || self.snap_epoch != state.last_snap_epoch;
        state.last_snap_epoch = self.snap_epoch;
        if snap {
            state.last_key_change = None;
            state.last_key.clone_from(&self.cover_key);
            return None;
        }
        if self.cover_key != state.last_key {
            if state.last_key.is_some() && self.cover_key.is_some() {
                state.last_key_change = Some(std::time::Instant::now());
            }
            state.last_key.clone_from(&self.cover_key);
        }
        if let Some(change) = state.last_key_change {
            if change.elapsed().as_secs_f32() >= COVER_SWAP_DURATION + 0.05 {
                state.last_key_change = None;
            } else if matches!(
                event,
                iced::Event::Window(iced::window::Event::RedrawRequested(_))
            ) {
                return Some(shader::Action::request_redraw());
            }
        }
        None
    }

    fn draw(
        &self,
        _state: &CoverFxState,
        _cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> TheaterCoverFxPrimitive {
        // Full-window layer: the viewport is the real window size and the cover
        // center is passed in the same logical pixel space, so the SDF, cover
        // UVs and glow sampling are never clipped or stretched.
        TheaterCoverFxPrimitive {
            uniform: CoverFxUniform {
                viewport: [
                    bounds.width.max(1.0),
                    bounds.height.max(1.0),
                    self.cover_cx,
                    self.cover_cy,
                ],
                geom: [
                    self.cover_side.max(1.0),
                    self.glow_pad.max(1.0),
                    self.reveal.clamp(0.0, 1.0),
                    self.corner_radius,
                ],
                flags: [0.0, 0.0, self.beat_level, 0.0],
                swap: [1.0, 0.0, 0.0, 0.0],
                fallback_glow: self.fallback_glow_color,
            },
            handle: self.handle.clone(),
            cover_key: self.cover_key.clone(),
            wave_flip: self.wave_flip,
            allow_swap: self.allow_swap,
            snap_epoch: self.snap_epoch,
        }
    }
}

#[derive(Debug)]
pub(crate) struct TheaterCoverFxPrimitive {
    uniform: CoverFxUniform,
    handle: Option<iced::widget::image::Handle>,
    cover_key: Option<String>,
    wave_flip: f32,
    allow_swap: bool,
    snap_epoch: u64,
}

impl shader::Primitive for TheaterCoverFxPrimitive {
    type Pipeline = TheaterCoverFxPipeline;

    fn prepare(
        &self,
        pipeline: &mut TheaterCoverFxPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let snap = !self.allow_swap || self.snap_epoch != pipeline.last_snap_epoch;
        pipeline.last_snap_epoch = self.snap_epoch;
        if snap {
            pipeline.swap_start = None;
            pipeline.has_old_texture = false;
        }

        // Upload texture FIRST when the handle changed so `has_texture` is
        // accurate on the very first frame.
        let current_id = self.handle.as_ref().map(|h| h.id());
        if current_id != pipeline.uploaded_id {
            if let Some(handle) = &self.handle {
                let cover_rgba = match handle {
                    iced::widget::image::Handle::Bytes(_, bytes) => {
                        match image::load_from_memory(bytes).ok() {
                            Some(img) => {
                                let (w, h) = (img.width(), img.height());
                                let rgba = if w > 512 || h > 512 {
                                    let (nw, nh) = if w > h {
                                        (512u32, ((h as f32 * 512.0 / w as f32) as u32).max(1))
                                    } else {
                                        (((w as f32 * 512.0 / h as f32) as u32).max(1), 512u32)
                                    };
                                    image::imageops::resize(
                                        &img,
                                        nw,
                                        nh,
                                        image::imageops::FilterType::Triangle,
                                    )
                                } else {
                                    img.to_rgba8()
                                };
                                Some(rgba)
                            }
                            None => None,
                        }
                    }
                    iced::widget::image::Handle::Rgba {
                        width,
                        height,
                        pixels,
                        ..
                    } => {
                        let (w, h) = (*width, *height);
                        let img = if w > 512 || h > 512 {
                            let (nw, nh) = if w > h {
                                (512u32, ((h as f32 * 512.0 / w as f32) as u32).max(1))
                            } else {
                                (((w as f32 * 512.0 / h as f32) as u32).max(1), 512u32)
                            };
                            let src = image::RgbaImage::from_raw(w, h, pixels.to_vec());
                            match src {
                                Some(img) => image::imageops::resize(
                                    &img,
                                    nw,
                                    nh,
                                    image::imageops::FilterType::Triangle,
                                ),
                                None => image::RgbaImage::new(1, 1),
                            }
                        } else {
                            match image::RgbaImage::from_raw(w, h, pixels.to_vec()) {
                                Some(img) => img,
                                None => image::RgbaImage::new(1, 1),
                            }
                        };
                        Some(img)
                    }
                    iced::widget::image::Handle::Path(..) => None,
                };

                if let Some(cover_rgba) = cover_rgba {
                    // Shift the previous cover into the "old" slot ONLY when
                    // the album/station key actually changed — an 80 px mini ->
                    // large art upgrade for the same song replaces the live
                    // texture in place without touching `old_cover_tex`.
                    if !snap && pipeline.has_texture && self.cover_key != pipeline.uploaded_key {
                        pipeline.wave_flip = if self.wave_flip < 0.0 { -1.0 } else { 1.0 };
                        let new_cover_tex = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("theater cover fx cover texture"),
                            size: wgpu::Extent3d {
                                width: cover_rgba.width(),
                                height: cover_rgba.height(),
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::COPY_DST
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &new_cover_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            cover_rgba.as_ref(),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(cover_rgba.width() * 4),
                                rows_per_image: None,
                            },
                            wgpu::Extent3d {
                                width: cover_rgba.width(),
                                height: cover_rgba.height(),
                                depth_or_array_layers: 1,
                            },
                        );
                        pipeline.old_cover_texture =
                            std::mem::replace(&mut pipeline.cover_texture, new_cover_tex);
                        pipeline.old_cover_view = pipeline
                            .old_cover_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        pipeline.cover_view = pipeline
                            .cover_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());

                        // True AE Deep Glow source: the 48×48 cover is placed
                        // centered at (24, 24) inside a black 96×96 canvas and
                        // Gaussian-blurred by 6.5 px. Sampling `glow_tex` at
                        // `guv = cuv * 0.5 + 0.25` then hits pure black padding
                        // around the cover — zero stretched border streaks.
                        pipeline.swap_count = pipeline.swap_count.wrapping_add(1);
                        let small = image::imageops::resize(
                            &cover_rgba,
                            48,
                            48,
                            image::imageops::FilterType::Triangle,
                        );
                        let mut padded = image::RgbaImage::new(96, 96);
                        image::imageops::overlay(&mut padded, &small, 24, 24);
                        let glow_img = image::imageops::blur(&padded, 6.5);
                        let glow_tex = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("theater cover fx glow texture"),
                            size: wgpu::Extent3d {
                                width: 96,
                                height: 96,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::COPY_DST
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &glow_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            glow_img.as_ref(),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(96 * 4),
                                rows_per_image: None,
                            },
                            wgpu::Extent3d {
                                width: 96,
                                height: 96,
                                depth_or_array_layers: 1,
                            },
                        );
                        pipeline.old_glow_texture =
                            std::mem::replace(&mut pipeline.glow_texture, glow_tex);
                        pipeline.old_glow_view = pipeline
                            .old_glow_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        pipeline.glow_view = pipeline
                            .glow_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        pipeline.has_old_texture = true;
                        // Kick off the Cover Wave immediately on the frame
                        // the old texture is shifted — no 1-frame delay. Re-roll
                        // the wave seed from the cover key + swap counter so
                        // even a repeated album gets a fresh wave path.
                        pipeline.swap_start = Some(std::time::Instant::now());
                        pipeline.swap_seed = match &self.cover_key {
                            Some(key) => {
                                let mut h: u64 = 14695981039346656037;
                                for &b in key.as_bytes() {
                                    h = h.wrapping_mul(1099511628211).wrapping_add(b as u64);
                                }
                                h = h
                                    .wrapping_add(pipeline.swap_count as u64)
                                    .wrapping_mul(1099511628211);
                                (h % 1000) as f32 / 37.0
                            }
                            None => 0.0,
                        };
                    } else {
                        // First texture: just upload, no old slot to preserve.
                        let cover_tex = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("theater cover fx cover texture"),
                            size: wgpu::Extent3d {
                                width: cover_rgba.width(),
                                height: cover_rgba.height(),
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::COPY_DST
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &cover_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            cover_rgba.as_ref(),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(cover_rgba.width() * 4),
                                rows_per_image: None,
                            },
                            wgpu::Extent3d {
                                width: cover_rgba.width(),
                                height: cover_rgba.height(),
                                depth_or_array_layers: 1,
                            },
                        );
                        pipeline.cover_texture = cover_tex;
                        pipeline.cover_view = pipeline
                            .cover_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());

                        // Same black-padded 96×96 Deep Glow source for the
                        // first upload (no old slot to preserve yet).
                        let small = image::imageops::resize(
                            &cover_rgba,
                            48,
                            48,
                            image::imageops::FilterType::Triangle,
                        );
                        let mut padded = image::RgbaImage::new(96, 96);
                        image::imageops::overlay(&mut padded, &small, 24, 24);
                        let glow_img = image::imageops::blur(&padded, 6.5);
                        let glow_tex = device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("theater cover fx glow texture"),
                            size: wgpu::Extent3d {
                                width: 96,
                                height: 96,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::COPY_DST
                                | wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                        });
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &glow_tex,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            glow_img.as_ref(),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(96 * 4),
                                rows_per_image: None,
                            },
                            wgpu::Extent3d {
                                width: 96,
                                height: 96,
                                depth_or_array_layers: 1,
                            },
                        );
                        pipeline.glow_texture = glow_tex;
                        pipeline.glow_view = pipeline
                            .glow_texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                    }

                    // Rebuild the bind group with all 6 bindings.
                    pipeline.bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("theater cover fx bind group"),
                        layout: &pipeline.bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: pipeline.uniform.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&pipeline.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&pipeline.cover_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&pipeline.glow_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 4,
                                resource: wgpu::BindingResource::TextureView(
                                    &pipeline.old_cover_view,
                                ),
                            },
                            wgpu::BindGroupEntry {
                                binding: 5,
                                resource: wgpu::BindingResource::TextureView(
                                    &pipeline.old_glow_view,
                                ),
                            },
                        ],
                    });

                    pipeline.uploaded_id = Some(handle.id());
                    pipeline.uploaded_key.clone_from(&self.cover_key);
                    pipeline.has_texture = true;
                } else {
                    pipeline.has_texture = false;
                    pipeline.uploaded_id = None;
                    pipeline.uploaded_key = None;
                }
            } else {
                pipeline.has_texture = false;
                pipeline.uploaded_id = None;
                pipeline.uploaded_key = None;
            }
        }

        // Write uniform buffer AFTER texture state is settled.
        let (swap_mix, swap_clock) = match pipeline.swap_start {
            Some(start) => {
                let clock = start.elapsed().as_secs_f32();
                let mix = (clock / COVER_SWAP_DURATION).clamp(0.0, 1.0);
                if mix >= 1.0 {
                    pipeline.swap_start = None;
                    (1.0, 0.0)
                } else {
                    (mix, clock)
                }
            }
            None => (1.0, 0.0),
        };
        let mut uniform = self.uniform;
        uniform.flags[0] = if pipeline.has_texture { 1.0 } else { 0.0 };
        uniform.flags[1] = if pipeline.decode_srgb { 1.0 } else { 0.0 };
        uniform.flags[3] = pipeline.wave_flip;
        uniform.swap = [
            swap_mix,
            swap_clock,
            pipeline.swap_seed,
            if pipeline.has_old_texture { 1.0 } else { 0.0 },
        ];
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    fn draw(
        &self,
        pipeline: &TheaterCoverFxPipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) -> bool {
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &pipeline.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

pub(crate) struct TheaterCoverFxPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    sampler: wgpu::Sampler,
    cover_texture: wgpu::Texture,
    cover_view: wgpu::TextureView,
    glow_texture: wgpu::Texture,
    glow_view: wgpu::TextureView,
    old_cover_texture: wgpu::Texture,
    old_cover_view: wgpu::TextureView,
    old_glow_texture: wgpu::Texture,
    old_glow_view: wgpu::TextureView,
    uploaded_id: Option<iced::advanced::image::Id>,
    uploaded_key: Option<String>,
    has_texture: bool,
    has_old_texture: bool,
    decode_srgb: bool,
    swap_start: Option<std::time::Instant>,
    /// Wave-path seed: re-rolled from `cover_key` + `swap_count` on every
    /// track switch so even repeating albums get a fresh random path.
    swap_seed: f32,
    swap_count: u32,
    /// Cover wave direction: `+1.0` = L→R, `-1.0` = R→L. Snapshotted from
    /// the primitive on each cover swap so the cover and backdrop waves
    /// always travel in the same horizontal direction.
    wave_flip: f32,
    last_snap_epoch: u64,
}

impl shader::Pipeline for TheaterCoverFxPipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        use wgpu::util::DeviceExt;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("theater cover fx shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(WGSL)),
        });

        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("theater cover fx uniform"),
            size: std::mem::size_of::<CoverFxUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("theater cover fx sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // 1x1 transparent dummy texture for cover.
        let dummy_data: [u8; 4] = [0, 0, 0, 0];
        let cover_texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("theater cover fx cover texture (dummy)"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &dummy_data,
        );
        let cover_view = cover_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1 transparent dummy texture for glow.
        let glow_texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("theater cover fx glow texture (dummy)"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &dummy_data,
        );
        let glow_view = glow_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1 transparent dummy texture for old_cover.
        let old_cover_texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("theater cover fx old cover texture (dummy)"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &dummy_data,
        );
        let old_cover_view = old_cover_texture.create_view(&wgpu::TextureViewDescriptor::default());

        // 1x1 transparent dummy texture for old_glow.
        let old_glow_texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("theater cover fx old glow texture (dummy)"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &dummy_data,
        );
        let old_glow_view = old_glow_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("theater cover fx bind group layout"),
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
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("theater cover fx bind group (initial)"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&cover_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&glow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&old_cover_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&old_glow_view),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("theater cover fx pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("theater cover fx pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            bind_group,
            bind_group_layout,
            uniform,
            sampler,
            cover_texture,
            cover_view,
            glow_texture,
            glow_view,
            old_cover_texture,
            old_cover_view,
            old_glow_texture,
            old_glow_view,
            uploaded_id: None,
            uploaded_key: None,
            has_texture: false,
            has_old_texture: false,
            decode_srgb: format.is_srgb(),
            swap_start: None,
            swap_seed: 0.0,
            swap_count: 0,
            wave_flip: 1.0,
            last_snap_epoch: 0,
        }
    }
}

/// Build the Theater Mode cover-fx shader widget.
///
/// The widget is a **full-window** transparent shader layer:
/// `.width(Length::Fill).height(Length::Fill)`. `cover_cx`/`cover_cy` place the
/// rounded cover in logical window pixels (the caller computes them from the
/// same `size` the responsive container hands its children), `cover_side` sets
/// its square side, `glow_pad` the DeepGlow reach (`geom.y`), `reveal` drives
/// both the DeepGlow emergence and the cover blur-in/blur-out (0.0 = fully
/// blurred/faded, 1.0 = sharp and fully opaque). `beat_level` is the always-on
/// Theater Cover Beat (0.0 = idle, 1.0 = full kick) — a light cover pulse and
/// a reactive DeepGlow exposure boost. On track switch a Cover Wave
/// transition animates between the previous and new cover art.
#[expect(
    clippy::too_many_arguments,
    reason = "full-window cover geometry, reveal, beat level, wave flip, corner radius, and fallback glow tint"
)]
pub(crate) fn theater_cover_fx<'a, Message: 'a>(
    handle: Option<iced::widget::image::Handle>,
    cover_key: Option<String>,
    cover_cx: f32,
    cover_cy: f32,
    cover_side: f32,
    glow_pad: f32,
    reveal: f32,
    beat_level: f32,
    wave_flip: f32,
    corner_radius: f32,
    fallback_glow_color: [f32; 4],
    allow_swap: bool,
    snap_epoch: u64,
) -> iced::Element<'a, Message> {
    iced::widget::shader(TheaterCoverFxProgram {
        handle,
        cover_key,
        cover_cx,
        cover_cy,
        cover_side: cover_side.max(1.0),
        glow_pad,
        reveal: reveal.clamp(0.0, 1.0),
        beat_level: beat_level.clamp(0.0, 1.0),
        wave_flip,
        corner_radius,
        fallback_glow_color,
        allow_swap,
        snap_epoch,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .boxed()
}

#[cfg(test)]
mod tests {
    use iced::wgpu::naga;

    use super::*;

    /// wgpu validates the WGSL at first paint and panics on an error; this
    /// runs the same naga parse + validation so a shader typo fails tests.
    #[test]
    fn theater_cover_fx_wgsl_compiles() {
        let module = naga::front::wgsl::parse_str(WGSL).unwrap_or_else(|e| {
            panic!(
                "{}",
                e.emit_to_string_with_path(WGSL, "theater_cover_fx.wgsl")
            )
        });
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| {
            panic!(
                "{}",
                e.emit_to_string_with_path(WGSL, "theater_cover_fx.wgsl")
            )
        });
    }

    /// `bytemuck::Pod` turns a Rust/WGSL drift into silent reinterpretation:
    /// pin the WGSL struct's size (as naga lays it out) against this declaration.
    #[test]
    fn cover_fx_uniform_matches_wgsl_layout() {
        let module = naga::front::wgsl::parse_str(WGSL).unwrap_or_else(|e| panic!("{e}"));
        let mut layouter = naga::proc::Layouter::default();
        layouter
            .update(module.to_ctx())
            .unwrap_or_else(|e| panic!("{e}"));
        let (handle, ty) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some("CoverFxUniform"))
            .unwrap_or_else(|| panic!("theater_cover_fx.wgsl lost `struct CoverFxUniform`"));
        assert_eq!(
            layouter[handle].size as usize,
            std::mem::size_of::<CoverFxUniform>(),
            "WGSL `CoverFxUniform` and Rust `CoverFxUniform` sizes differ"
        );
        let naga::TypeInner::Struct { members, .. } = &ty.inner else {
            panic!("`CoverFxUniform` is not a struct");
        };
        let names: Vec<_> = members.iter().filter_map(|m| m.name.as_deref()).collect();
        assert_eq!(
            names,
            ["viewport", "geom", "flags", "swap", "fallback_glow"],
            "WGSL `CoverFxUniform` fields drifted from Rust declaration"
        );
    }
}
