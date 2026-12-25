//! Cinematic background shader for Theater Mode.
//!
//! A soft, smooth, calm full-screen WGSL backdrop derived from the playing
//! cover's palette (or the active theme's accent when no cover is playing).
//! The shader is a tuned port of Shadertoy's `tdG3Rd` ("Base warp fBM" by
//! trinketMage): quintic C2 value noise, gentle 4-octave fBM, two-stage
//! domain warp, silky colour mixing, a cinematic vignette, 1/255 dithering,
//! and a SapphireFX-style `DissolveLuma` reveal driven by `params.x`.
//!
//! Track switches trigger a **Radiant Lyrics-style Backdrop Wave**: a diagonal
//! organic liquid wave with ripples and a glowing crest that transitions
//! between the outgoing and incoming palettes over ~1.85 s.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use iced::{
    Element, Length, Rectangle, Widget as _, mouse, wgpu,
    widget::shader::{self, Viewport},
};

use crate::theme::{self, AccentSeed, CoverPalette};

// ---------------------------------------------------------------------------
// Palette helper
// ---------------------------------------------------------------------------

/// Chroma floor below which a cover seed is treated as monochrome (B&W /
/// grayscale): we keep `chroma = 0.0` rather than shifting a meaningless hue
/// into red/pink.
const MONOCHROME_CHROMA_FLOOR: f32 = 0.025;

/// Shift an `AccentSeed`'s Oklch hue by `delta_rad` while preserving its
/// genuine chroma. Monochrome seeds stay strictly achromatic (`chroma = 0.0`).
fn shifted_seed(seed: AccentSeed, delta_rad: f32) -> AccentSeed {
    if seed.chroma < MONOCHROME_CHROMA_FLOOR {
        return AccentSeed {
            lightness: seed.lightness,
            chroma: 0.0,
            hue: 0.0,
        };
    }
    AccentSeed {
        lightness: seed.lightness,
        chroma: (seed.chroma * 1.10).min(0.32),
        hue: (seed.hue + delta_rad).rem_euclid(std::f32::consts::TAU),
    }
}

/// Derive 4 display-space RGBA colors `[deep_base, primary_mid, secondary_mid, highlight]`
/// from the playing cover's `CoverPalette` (or fall back to the active theme's
/// bg/accent).
///
/// Monochrome (B&W / grayscale) covers stay strictly monochrome across all four
/// lightness tiers (deep obsidian → charcoal → slate → silver) with zero fake
/// hue injection.
pub(crate) fn theater_palette_from_cover(palette: Option<&CoverPalette>) -> [[f32; 4]; 4] {
    let rgb = |c: iced::Color| [c.r, c.g, c.b, 1.0];

    match palette {
        Some(cp) => {
            let colors = cp.colors();
            let primary = cp.primary();

            // If every extracted seed is achromatic, keep the entire backdrop
            // cleanly monochrome so B&W artwork never sprouts red/pink tints.
            if colors.iter().all(|s| s.chroma < MONOCHROME_CHROMA_FLOOR) {
                let neutral = AccentSeed {
                    lightness: primary.lightness,
                    chroma: 0.0,
                    hue: 0.0,
                };
                return [
                    rgb(neutral.tone(0.08)),
                    rgb(neutral.tone(0.18)),
                    rgb(neutral.tone(0.28)),
                    rgb(neutral.tone(0.42)),
                ];
            }

            // Deep dark shadow valleys tinted by the primary accent.
            let c0 = rgb(primary.tone(0.09));
            // Rich primary mid-dark tone.
            let c1 = rgb(primary.tone(0.24));

            // Distinct secondary ribbon: use the cover's 2nd seed when present
            // and chromatic, otherwise an analogous hue shift (+0.55 rad ≈ +32°).
            let second = if colors.len() > 1 && colors[1].chroma >= MONOCHROME_CHROMA_FLOOR {
                colors[1]
            } else {
                shifted_seed(primary, 0.55)
            };
            let c2 = rgb(second.tone(0.35));

            // Luminous highlight stream: 3rd seed when present and chromatic,
            // otherwise a counter-shift (-0.50 rad ≈ -29°).
            let third = if colors.len() > 2 && colors[2].chroma >= MONOCHROME_CHROMA_FLOOR {
                colors[2]
            } else if colors.len() > 1 && colors[1].chroma >= MONOCHROME_CHROMA_FLOOR {
                shifted_seed(colors[1], -0.45)
            } else {
                shifted_seed(primary, -0.50)
            };
            let c3 = rgb(third.tone(0.47));

            [c0, c1, c2, c3]
        }
        None => {
            let bg = theme::bg0_hard();
            let accent = theme::accent();
            let bright = theme::accent_bright();
            let mid = iced::Color::from_rgb(
                bg.r * 0.5 + accent.r * 0.5,
                bg.g * 0.5 + accent.g * 0.5,
                bg.b * 0.5 + accent.b * 0.5,
            );
            [rgb(bg), rgb(mid), rgb(accent), rgb(bright)]
        }
    }
}

/// Return true if any RGB channel (first 3 elements) of any palette row
/// differs by more than `0.015` between the two palettes.
fn colors_differ(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> bool {
    for (row_a, row_b) in a.iter().zip(b.iter()) {
        for i in 0..3 {
            if (row_a[i] - row_b[i]).abs() > 0.015 {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Shader Program
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct BackdropProgramState {
    last_playing: Option<bool>,
    ramp_until: Option<Instant>,
}

/// State carried by the shader widget across frames.
pub(crate) struct TheaterBackdropProgram {
    colors: [[f32; 4]; 4],
    started_at: Instant,
    reveal: f32,
    beat_level: f32,
    wave_flip: f32,
    animate: bool,
    playing: bool,
    snap_epoch: u64,
}

impl TheaterBackdropProgram {
    #[expect(
        clippy::too_many_arguments,
        reason = "backdrop shader builder receiving palette, clock origin, reveal, beat, wave flip, animate flag, playing state, and snap epoch"
    )]
    pub(crate) fn theater_backdrop<'a, Message: 'a>(
        colors: [[f32; 4]; 4],
        started_at: Instant,
        reveal: f32,
        beat_level: f32,
        wave_flip: f32,
        animate: bool,
        playing: bool,
        snap_epoch: u64,
    ) -> Element<'a, Message> {
        iced::widget::shader(TheaterBackdropProgram {
            colors,
            started_at,
            reveal,
            beat_level: beat_level.clamp(0.0, 1.0),
            wave_flip,
            animate,
            playing,
            snap_epoch,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .boxed()
    }
}

impl<Message> shader::Program<Message> for TheaterBackdropProgram {
    type State = BackdropProgramState;
    type Primitive = TheaterBackdropPrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        let now = Instant::now();
        if state.last_playing != Some(self.playing) {
            if state.last_playing.is_some() {
                state.ramp_until = Some(now + Duration::from_millis(1600));
            }
            state.last_playing = Some(self.playing);
        }
        let ramping = state.ramp_until.is_some_and(|until| now < until);
        if !ramping {
            state.ramp_until = None;
        }
        if self.animate
            && (self.playing || ramping || current_backdrop_wave().is_some())
            && matches!(
                event,
                iced::Event::Window(iced::window::Event::RedrawRequested(_))
            )
        {
            Some(shader::Action::request_redraw())
        } else {
            None
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        let time = self.started_at.elapsed().as_secs_f32();
        TheaterBackdropPrimitive {
            bounds,
            time,
            reveal: self.reveal.clamp(0.0, 1.0),
            beat_level: self.beat_level,
            wave_flip: self.wave_flip,
            animate: self.animate,
            playing: self.playing,
            snap_epoch: self.snap_epoch,
            target_colors: self.colors,
        }
    }
}

// ---------------------------------------------------------------------------
// Primitive
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct TheaterBackdropPrimitive {
    bounds: Rectangle,
    time: f32,
    reveal: f32,
    beat_level: f32,
    wave_flip: f32,
    animate: bool,
    playing: bool,
    snap_epoch: u64,
    target_colors: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BackdropUniform {
    frame: [f32; 4],  // [width, height, time, decode_srgb]
    params: [f32; 4], // [reveal, wave_mix (0..1), wave_clock (secs), 0.0]
    fx: [f32; 4],     // [beat_level, wave_flip, 0.0, 0.0]
    c0: [f32; 4],     // new/current palette
    c1: [f32; 4],
    c2: [f32; 4],
    c3: [f32; 4],
    old_c0: [f32; 4], // outgoing palette during wave swap
    old_c1: [f32; 4],
    old_c2: [f32; 4],
    old_c3: [f32; 4],
}

// SAFETY: `repr(C)`, every field an `f32` array, no padding (all 16-byte
// rows), so any bit pattern is valid and the bytes are fully initialized.
unsafe impl bytemuck::Pod for BackdropUniform {}
unsafe impl bytemuck::Zeroable for BackdropUniform {}

impl shader::Primitive for TheaterBackdropPrimitive {
    type Pipeline = TheaterBackdropPipeline;

    fn prepare(
        &self,
        pipeline: &mut TheaterBackdropPipeline,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let now = Instant::now();
        let dt = now
            .duration_since(pipeline.last_prepare)
            .as_secs_f32()
            .min(0.05);
        pipeline.last_prepare = now;

        let snap = !self.animate || self.snap_epoch != pipeline.last_snap_epoch;
        pipeline.last_snap_epoch = self.snap_epoch;

        if pipeline.first_prepare {
            pipeline.anim_time = self.time;
            pipeline.time_speed = if self.playing { 1.0 } else { 0.0 };
        } else {
            let target_speed = if self.playing { 1.0 } else { 0.0 };
            let rate = if self.playing { 3.5 } else { 2.8 };
            let alpha = 1.0 - (-dt * rate).exp();
            pipeline.time_speed += (target_speed - pipeline.time_speed) * alpha;
            if (target_speed - pipeline.time_speed).abs() < 0.002 {
                pipeline.time_speed = target_speed;
            }
            pipeline.anim_time += dt * pipeline.time_speed;
        }

        if pipeline.first_prepare || snap {
            pipeline.old_colors = self.target_colors;
            pipeline.new_colors = self.target_colors;
            pipeline.wave_start = None;
            if let Ok(mut guard) = ACTIVE_WAVE.lock() {
                *guard = None;
            }
            pipeline.first_prepare = false;
        } else if colors_differ(&pipeline.new_colors, &self.target_colors) {
            // A palette change was detected.  If a wave was already in
            // flight, lerp the outgoing palette forward to where the
            // interrupted wave had reached; otherwise the outgoing palette
            // is simply the current one.
            if let Some(start) = pipeline.wave_start {
                let t = (now.duration_since(start).as_secs_f32() / BACKDROP_WAVE_DURATION)
                    .clamp(0.0, 1.0);
                for (old, new) in pipeline
                    .old_colors
                    .iter_mut()
                    .zip(pipeline.new_colors.iter())
                {
                    for (o, n) in old.iter_mut().zip(new.iter()) {
                        *o += (n - *o) * t;
                    }
                }
            } else {
                pipeline.old_colors = pipeline.new_colors;
            }
            pipeline.new_colors = self.target_colors;
            pipeline.wave_counter = pipeline.wave_counter.wrapping_add(1);
            let c = &self.target_colors[1];
            let hash_frac = (c[0] * 0.1031 + c[1] * 0.1113 + c[2] * 0.1231).fract();
            pipeline.wave_seed =
                ((pipeline.wave_counter as f32 * 0.618_034 + hash_frac).fract()) * 1000.0;
            pipeline.wave_flip = if self.wave_flip < 0.0 { -1.0 } else { 1.0 };
            pipeline.wave_start = Some(now);
            if let Ok(mut guard) = ACTIVE_WAVE.lock() {
                *guard = Some(BackdropWaveState {
                    start: now,
                    duration: BACKDROP_WAVE_DURATION,
                    seed: pipeline.wave_seed,
                    flip: pipeline.wave_flip,
                });
            }
        }

        // Compute wave clock and wave mix from the (possibly just-set)
        // wave_start.
        let (wave_clock, wave_mix) = if let Some(start) = pipeline.wave_start {
            let clock = now.duration_since(start).as_secs_f32();
            let mix = (clock / BACKDROP_WAVE_DURATION).clamp(0.0, 1.0);
            if mix >= 1.0 {
                pipeline.wave_start = None;
                if let Ok(mut guard) = ACTIVE_WAVE.lock() {
                    *guard = None;
                }
                pipeline.old_colors = pipeline.new_colors;
                (0.0, 1.0)
            } else {
                (clock, mix)
            }
        } else {
            (0.0, 1.0)
        };

        let uniform = BackdropUniform {
            frame: [
                self.bounds.width.max(1.0),
                self.bounds.height.max(1.0),
                pipeline.anim_time,
                if pipeline.decode_srgb { 1.0 } else { 0.0 },
            ],
            params: [self.reveal, wave_mix, wave_clock, pipeline.wave_seed],
            fx: [self.beat_level, pipeline.wave_flip, 0.0, 0.0],
            c0: pipeline.new_colors[0],
            c1: pipeline.new_colors[1],
            c2: pipeline.new_colors[2],
            c3: pipeline.new_colors[3],
            old_c0: pipeline.old_colors[0],
            old_c1: pipeline.old_colors[1],
            old_c2: pipeline.old_colors[2],
            old_c3: pipeline.old_colors[3],
        };

        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&uniform));
    }

    fn draw(
        &self,
        pipeline: &TheaterBackdropPipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) -> bool {
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &pipeline.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

// ---------------------------------------------------------------------------
// Pipeline
// ---------------------------------------------------------------------------

/// Duration of the Backdrop Wave transition in seconds.  A slower, more
/// deliberate cinematic fabric-tear (1.85 s) than the Radiant Lyrics panel's
/// `KAWARP_BLEND_MS = 1000`.
pub(crate) const BACKDROP_WAVE_DURATION: f32 = 1.85;

// ---------------------------------------------------------------------------
// Shared wave state (CPU mirror for the lyrics widget)
// ---------------------------------------------------------------------------

/// Snapshot of the active backdrop tear-wave, mirrored on the CPU so the
/// lyrics widget can transition along the exact same wavy tear line.
#[allow(
    dead_code,
    reason = "exported for the lyrics widget's tear-line transition; consumed outside this module"
)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct BackdropWaveState {
    pub start: Instant,
    pub duration: f32,
    pub seed: f32,
    pub flip: f32,
}

/// Module-level store for the currently-active backdrop wave.  Locked only
/// briefly in `prepare` and `current_backdrop_wave`; never `.unwrap()`-ed.
static ACTIVE_WAVE: Mutex<Option<BackdropWaveState>> = Mutex::new(None);

/// Return the currently-active backdrop wave, or `None` when no wave is in
/// flight or the previous one has expired.
#[allow(
    dead_code,
    reason = "exported for the lyrics widget's tear-line transition; consumed outside this module"
)]
pub(crate) fn current_backdrop_wave() -> Option<BackdropWaveState> {
    ACTIVE_WAVE
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|s| s.start.elapsed().as_secs_f32() < s.duration)
}

/// WGSL `fract` — `x - floor(x)` — which is *not* what `f32::fract()` does
/// (Rust's `fract` is `x - trunc(x)` and can be negative).
#[allow(
    dead_code,
    reason = "WGSL mirror used by backdrop_wave_side and the lyrics widget"
)]
fn wgsl_fract(x: f32) -> f32 {
    x - x.floor()
}

/// WGSL `smoothstep(edge0, edge1, x)` — Hermite interpolation between 0 and 1.
#[allow(
    dead_code,
    reason = "WGSL mirror used by backdrop_wave_side and the lyrics widget"
)]
fn wgsl_smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 1:1 mirror of the WGSL `hash` (see `WGSL` source in this file).
#[allow(
    dead_code,
    reason = "WGSL mirror used by backdrop_wave_side and the lyrics widget"
)]
fn wgsl_hash(p: [f32; 2]) -> f32 {
    let mut p3 = [
        wgsl_fract(p[0] * 0.1031),
        wgsl_fract(p[1] * 0.1031),
        wgsl_fract(p[0] * 0.1031),
    ];
    let dot = p3[0] * (p3[1] + 33.33) + p3[1] * (p3[2] + 33.33) + p3[2] * (p3[0] + 33.33);
    p3[0] += dot;
    p3[1] += dot;
    p3[2] += dot;
    wgsl_fract((p3[0] + p3[1]) * p3[2])
}

/// 1:1 mirror of the WGSL `noise` (quintic value noise).
#[allow(
    dead_code,
    reason = "WGSL mirror used by backdrop_wave_side and the lyrics widget"
)]
fn wgsl_noise(p: [f32; 2]) -> f32 {
    let i = [p[0].floor(), p[1].floor()];
    let f = [wgsl_fract(p[0]), wgsl_fract(p[1])];
    let u = [
        f[0] * f[0] * f[0] * (f[0] * (f[0] * 6.0 - 15.0) + 10.0),
        f[1] * f[1] * f[1] * (f[1] * (f[1] * 6.0 - 15.0) + 10.0),
    ];
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    mix(
        mix(
            wgsl_hash([i[0] + 0.0, i[1] + 0.0]),
            wgsl_hash([i[0] + 1.0, i[1] + 0.0]),
            u[0],
        ),
        mix(
            wgsl_hash([i[0] + 0.0, i[1] + 1.0]),
            wgsl_hash([i[0] + 1.0, i[1] + 1.0]),
            u[0],
        ),
        u[1],
    )
}

/// 1:1 mirror of the WGSL `fbm` (4 octaves, rot `mat2x2(0.8, 0.6, -0.6, 0.8)`).
///
/// WGSL `mat2x2` is column-major: `rot * q = [0.8*q.x - 0.6*q.y, 0.6*q.x + 0.8*q.y]`.
#[allow(
    dead_code,
    reason = "WGSL mirror used by backdrop_wave_side and the lyrics widget"
)]
fn wgsl_fbm(p: [f32; 2]) -> f32 {
    let mut value = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    let mut q = p;
    for _ in 0..4 {
        value += amp * wgsl_noise([q[0] * freq, q[1] * freq]);
        freq *= 2.0;
        amp *= 0.45;
        q = [0.8 * q[0] - 0.6 * q[1], 0.6 * q[0] + 0.8 * q[1]];
    }
    value
}

/// Pure 1:1 CPU mirror of the WGSL tear-line math (the `side` computation in
/// `fs_main`).  Returns `1.0` on the old/before side of the tear, `0.0` on the
/// new/after side.
#[allow(
    dead_code,
    reason = "exported for the lyrics widget's tear-line transition; consumed outside this module"
)]
#[allow(
    clippy::excessive_precision,
    reason = "kept verbatim from the WGSL source; f32 rounds it to the same value as 43_758.547"
)]
pub(crate) fn backdrop_wave_side(
    uv: [f32; 2],
    eased: f32,
    wclock: f32,
    seed: f32,
    flip: f32,
) -> f32 {
    let angle_hash = wgsl_fract((seed * 12.9898 + 78.233).sin() * 43758.5453);
    let flip = if flip < 0.0 { -1.0 } else { 1.0 };
    let ang = (angle_hash - 0.5) * 0.96;
    let dir = [ang.cos() * flip, ang.sin()];
    let perp = [-dir[1], dir[0]];
    let proj = (uv[0] - 0.5) * dir[0] + (uv[1] - 0.5) * dir[1] + 0.5;
    let freq = 5.5 + wgsl_fract(seed * 3.17) * 3.0;
    let along = uv[0] * perp[0] + uv[1] * perp[1];
    let warp_p = [uv[0] * 2.4 + seed * 0.37, uv[1] * 2.4 + wclock * 0.14];
    let fold_broad = (wgsl_fbm(warp_p) - 0.46) * 0.36;
    let fold_fine = (wgsl_fbm([
        uv[0] * 5.8 + fold_broad * 1.8 + seed * 0.19,
        uv[1] * 5.8 - wclock * 0.22 + seed * 0.19,
    ]) - 0.46)
        * 0.14;
    let wave_bend = (along * freq + wclock * 1.35 + seed).sin() * 0.085;
    let w = proj + wave_bend + fold_broad + fold_fine;
    let gap = w - (-0.60 + (1.60 - (-0.60)) * eased);
    wgsl_smoothstep(-0.07, 0.07, gap)
}

pub(crate) struct TheaterBackdropPipeline {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    old_colors: [[f32; 4]; 4],
    new_colors: [[f32; 4]; 4],
    wave_start: Option<Instant>,
    last_prepare: Instant,
    first_prepare: bool,
    decode_srgb: bool,
    wave_seed: f32,
    wave_counter: u32,
    wave_flip: f32,
    last_snap_epoch: u64,
    anim_time: f32,
    time_speed: f32,
}

impl shader::Pipeline for TheaterBackdropPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("theater backdrop shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(WGSL)),
        });

        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("theater backdrop uniform"),
            size: std::mem::size_of::<BackdropUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("theater backdrop bind group layout"),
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

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("theater backdrop bind group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("theater backdrop pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("theater backdrop pipeline"),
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
            uniform,
            old_colors: [[0.0; 4]; 4],
            new_colors: [[0.0; 4]; 4],
            wave_start: None,
            last_prepare: Instant::now(),
            first_prepare: true,
            decode_srgb: format.is_srgb(),
            wave_seed: 0.0,
            wave_counter: 0,
            wave_flip: 1.0,
            last_snap_epoch: 0,
            anim_time: 0.0,
            time_speed: 1.0,
        }
    }
}

// ---------------------------------------------------------------------------
// WGSL
// ---------------------------------------------------------------------------

const WGSL: &str = r#"
struct Backdrop {
    frame: vec4<f32>,
    params: vec4<f32>,
    fx: vec4<f32>,
    c0: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
    c3: vec4<f32>,
    old_c0: vec4<f32>,
    old_c1: vec4<f32>,
    old_c2: vec4<f32>,
    old_c3: vec4<f32>,
}

@group(0) @binding(0) var<uniform> backdrop: Backdrop;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    let pos = array(
        vec2(-1.0, -1.0),
        vec2( 3.0, -1.0),
        vec2(-1.0,  3.0),
    );
    let p = pos[idx];
    var out: VsOut;
    out.pos = vec4(p, 0.0, 1.0);
    out.uv = vec2(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn hash(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(
        mix(hash(i + vec2(0.0, 0.0)), hash(i + vec2(1.0, 0.0)), u.x),
        mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x),
        u.y,
    );
}

fn fbm(p: vec2<f32>) -> f32 {
    var value = 0.0;
    var amp = 0.5;
    var freq = 1.0;
    let rot = mat2x2<f32>(0.8, 0.6, -0.6, 0.8);
    var q = p;
    for (var i = 0u; i < 4u; i++) {
        value += amp * noise(q * freq);
        freq *= 2.0;
        amp *= 0.45;
        q = rot * q;
    }
    return value;
}

fn eval_backdrop(uv: vec2<f32>, aspect: f32, t: f32, beat: f32, col0: vec3<f32>, col1: vec3<f32>, col2: vec3<f32>, col3: vec3<f32>) -> vec4<f32> {
    // Radial bass-pressure zoom breathe on kick (no time speed-up).
    let centered = (uv - vec2(0.5, 0.5)) * vec2(aspect, 1.0) * (1.0 - beat * 0.038);
    let diag = mat2x2<f32>(0.88, -0.47, 0.47, 0.88) * centered;
    let p = diag * 1.15 + vec2(1.5, 1.5);

    // Organic domain-warp flex on kick: folds billow under acoustic pressure
    // and relaxes back between beats without speeding up `t`.
    let warp_q = 2.0 + beat * 0.48;
    let warp_r = 1.85 + beat * 0.42;
    let q = vec2(
        fbm(p + vec2(0.0, 0.0) + t * 0.55),
        fbm(p + vec2(5.2, 1.3) - t * 0.42),
    );
    let r = vec2(
        fbm(p + warp_q * q + vec2(1.7, 9.2) + t * 0.65),
        fbm(p + warp_q * q + vec2(8.3, 2.8) - t * 0.50),
    );
    let f = fbm(p + warp_r * r);

    let f_norm = clamp((f - 0.24) / 0.42, 0.0, 1.0);
    let q_norm = clamp((length(q) - 0.42) / 0.42, 0.0, 1.0);
    let r_norm = clamp((r.x - 0.28) / 0.36, 0.0, 1.0);
    let r2_norm = clamp((r.y - 0.30) / 0.36, 0.0, 1.0);

    var col = mix(col0, col1, smoothstep(0.10, 0.58, f_norm));
    col = mix(col, col2, smoothstep(0.28, 0.82, q_norm) * 0.80);
    col = mix(col, col3, smoothstep(0.45, 0.92, r_norm * 0.65 + r2_norm * 0.35) * 0.72);
    let shadow_pocket = smoothstep(0.42, 0.08, f_norm * 0.6 + q_norm * 0.4);
    col = mix(col, col0 * 0.55, shadow_pocket * 0.75);

    // Crisp metallic highlight ridge riding along the brightest colour (col3).
    let hi = r_norm * 0.65 + r2_norm * 0.35;
    let ridge = exp(-pow((hi - 0.72) / 0.052, 2.0)) * smoothstep(0.32, 0.82, f_norm);
    let ridge_core = exp(-pow((hi - 0.72) / 0.018, 2.0)) * smoothstep(0.40, 0.85, f_norm);
    let metal_tint = mix(col3 * 1.45, vec3<f32>(0.94, 0.96, 1.0), 0.52);
    col += metal_tint * (ridge * 0.24 + ridge_core * 0.30) * (1.0 + beat * 0.85);

    // Exposure + Shadow Lift on beat: brights flare, dark valleys lift open
    // with cover-tinted light instead of staying dead black.
    if beat > 0.001 {
        // Soft gamma lift raises dark shadow valleys while preserving tonal depth.
        col = pow(max(col, vec3<f32>(0.0001)), vec3<f32>(1.0 - beat * 0.20));
        // Exposure gain pushes highlights brighter + subtle tinted shadow lift.
        col = col * (1.0 + beat * 0.34) + col1 * (beat * 0.09);
        // Gentle filmic shoulder so bright peaks stay lush instead of clipping flat.
        col = col / (vec3<f32>(1.0) + col * (0.12 * beat));
    }

    // Silky organic fBM noise mask for the DissolveLuma enter/exit transition.
    let luma_map = clamp(f_norm * 0.65 + q_norm * 0.35, 0.0, 1.0);
    return vec4<f32>(col, luma_map);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let aspect = backdrop.frame.x / max(backdrop.frame.y, 1.0);
    let t = backdrop.frame.z * 0.055;
    let beat = clamp(backdrop.fx.x, 0.0, 1.0);

    // Backdrop Wave transition (Radiant Lyrics-style diagonal liquid wave).
    let lin = clamp(backdrop.params.y, 0.0, 1.0);
    let eased = lin * lin * (3.0 - 2.0 * lin);

    var col: vec3<f32>;
    var luma_map: f32;

    if eased < 0.002 {
        // Frame 0 of a new wave: 100% OLD palette — no flash of the new
        // colours before the wave seam has started moving.
        let result = eval_backdrop(uv, aspect, t, beat, backdrop.old_c0.rgb, backdrop.old_c1.rgb, backdrop.old_c2.rgb, backdrop.old_c3.rgb);
        col = result.rgb;
        luma_map = result.w;
    } else if eased <= 0.998 {
        // In-flight diagonal liquid wave — randomized per track switch.
        let wclock = backdrop.params.z;
        let seed = backdrop.params.w;
        let angle_hash = fract(sin(seed * 12.9898 + 78.233) * 43758.5453);
        let flip = select(1.0, -1.0, backdrop.fx.y < 0.0);
        let ang = (angle_hash - 0.5) * 0.96;
        let dir = vec2<f32>(cos(ang) * flip, sin(ang));
        let perp = vec2<f32>(-dir.y, dir.x);
        let proj = dot(uv - vec2<f32>(0.5), dir) + 0.5;
        let freq = 5.5 + fract(seed * 3.17) * 3.0;
        let env = smoothstep(0.0, 0.10, eased) * smoothstep(1.0, 0.90, eased);
        let along = dot(uv, perp);
        let warp_p = uv * 2.4 + vec2<f32>(seed * 0.37, wclock * 0.14);
        let fold_broad = (fbm(warp_p) - 0.46) * 0.36;
        let fold_fine = (fbm(uv * 5.8 + vec2<f32>(fold_broad * 1.8, -wclock * 0.22) + seed * 0.19) - 0.46) * 0.14;
        let wave_bend = sin(along * freq + wclock * 1.35 + seed) * 0.085;
        let w = proj + wave_bend + fold_broad + fold_fine;
        let gap = w - mix(-0.60, 1.60, eased);
        let side = smoothstep(-0.07, 0.07, gap);
        let bulge = exp(-abs(gap) * 6.0);
        let ripple = sin(gap * 34.0 - wclock * 3.0) * exp(-abs(gap) * 4.8);
        let shove = (dir * (bulge * 0.095 + ripple * 0.026) + perp * (fold_fine * bulge * 0.35)) * env;
        let before = eval_backdrop(uv + shove, aspect, t, beat, backdrop.old_c0.rgb, backdrop.old_c1.rgb, backdrop.old_c2.rgb, backdrop.old_c3.rgb);
        let after  = eval_backdrop(uv - shove, aspect, t, beat, backdrop.c0.rgb,  backdrop.c1.rgb,  backdrop.c2.rgb,  backdrop.c3.rgb);
        col = mix(after.rgb, before.rgb, side);
        col *= 1.0 + ripple * 0.14 * env;
        // Organic, slightly uneven luminous white tear seam that reads like
        // tearing luminous cloth rather than a ruler line.
        let tear_tex = 0.72 + 0.55 * fbm(uv * 9.0 + vec2<f32>(wclock * 0.3, seed));
        let seam_core = (exp(-abs(gap) * 16.0) * 0.92 + exp(-abs(gap) * 5.5) * 0.38) * env * clamp(tear_tex, 0.6, 1.25);
        let white_crest = mix(backdrop.c3.rgb, vec3<f32>(1.0), 0.88);
        col = mix(col, white_crest, clamp(seam_core, 0.0, 0.95));
        luma_map = mix(after.w, before.w, side);
    } else {
        // Idle / wave finished: 100% NEW palette.
        let result = eval_backdrop(uv, aspect, t, beat, backdrop.c0.rgb, backdrop.c1.rgb, backdrop.c2.rgb, backdrop.c3.rgb);
        col = result.rgb;
        luma_map = result.w;
    }

    // Subtle spatial vignette + ~10% overall darkening for legibility.
    let d = length(uv - vec2(0.5, 0.5));
    col *= (1.0 - smoothstep(0.38, 0.82, d) * 0.45) * 0.90;

    let dither = (hash(uv * 256.0) - 0.5) / 255.0;
    col += dither;

    // Clean velvety DissolveLuma reveal driven by the organic fBM noise mask.
    let softness = 0.22;
    let threshold = mix(0.95 + softness, -softness, backdrop.params.x);
    let mask = smoothstep(threshold - softness, threshold + softness, luma_map);

    if backdrop.frame.w > 0.5 {
        col = pow(max(col, vec3(0.0)), vec3(2.2));
    }

    return vec4<f32>(col, mask);
}
"#;

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use iced::wgpu::naga;

    use super::*;
    use crate::theme::AccentSeed;

    /// wgpu validates the WGSL at first paint and panics on an error; this
    /// runs the same naga parse + validation so a shader typo fails tests.
    #[test]
    fn theater_backdrop_wgsl_compiles() {
        let module = naga::front::wgsl::parse_str(WGSL).unwrap_or_else(|e| {
            panic!(
                "{}",
                e.emit_to_string_with_path(WGSL, "theater_backdrop.wgsl")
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
                e.emit_to_string_with_path(WGSL, "theater_backdrop.wgsl")
            )
        });
    }

    /// `bytemuck::Pod` turns a Rust/WGSL drift into silent reinterpretation:
    /// pin the WGSL struct's size (as naga lays it out) and its field order.
    #[test]
    fn backdrop_uniform_matches_wgsl_layout() {
        let module = naga::front::wgsl::parse_str(WGSL).unwrap_or_else(|e| panic!("{e}"));
        let mut layouter = naga::proc::Layouter::default();
        layouter
            .update(module.to_ctx())
            .unwrap_or_else(|e| panic!("{e}"));
        let (handle, ty) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some("Backdrop"))
            .unwrap_or_else(|| panic!("theater_backdrop.wgsl lost `struct Backdrop`"));
        assert_eq!(
            layouter[handle].size as usize,
            std::mem::size_of::<BackdropUniform>(),
            "WGSL `Backdrop` and Rust `BackdropUniform` sizes differ"
        );
        let naga::TypeInner::Struct { members, .. } = &ty.inner else {
            panic!("`Backdrop` is not a struct");
        };
        let names: Vec<_> = members.iter().filter_map(|m| m.name.as_deref()).collect();
        assert_eq!(
            names,
            [
                "frame", "params", "fx", "c0", "c1", "c2", "c3", "old_c0", "old_c1", "old_c2",
                "old_c3"
            ],
            "WGSL `Backdrop` fields drifted from `BackdropUniform`"
        );
    }

    /// Fallback (no cover), single-seed and multi-seed palettes all produce
    /// four well-formed RGBA rows.
    #[test]
    fn theater_palette_from_cover_handles_none_single_and_multi() {
        // Fallback: no cover palette.
        let none = theater_palette_from_cover(None);
        assert_eq!(none.len(), 4);
        for row in none {
            assert!(row.iter().all(|v| v.is_finite()));
        }

        // Single-seed palette.
        let single = CoverPalette::single(AccentSeed {
            lightness: 0.4,
            chroma: 0.15,
            hue: 1.2,
        });
        let one = theater_palette_from_cover(Some(&single));
        assert_eq!(one.len(), 4);
        for row in one {
            assert!(row.iter().all(|v| v.is_finite()));
        }

        // Multi-seed palette (3 seeds).
        let multi = CoverPalette::from_colors(
            vec![
                AccentSeed {
                    lightness: 0.3,
                    chroma: 0.2,
                    hue: 0.5,
                },
                AccentSeed {
                    lightness: 0.5,
                    chroma: 0.1,
                    hue: 2.0,
                },
                AccentSeed {
                    lightness: 0.7,
                    chroma: 0.25,
                    hue: 4.0,
                },
            ],
            0.45,
        )
        .expect("three seeds");
        let three = theater_palette_from_cover(Some(&multi));
        assert_eq!(three.len(), 4);
        for row in three {
            assert!(row.iter().all(|v| v.is_finite()));
        }
    }

    /// `backdrop_wave_side` at `eased = 0.0` — the wave has not started, so
    /// every UV in [0,1]×[0,1] must be on the old side (~1.0).
    #[test]
    fn backdrop_wave_side_eased_zero_all_old() {
        let seed = 42.0;
        let wclock = 0.3;
        for u in 0..=10 {
            for v in 0..=10 {
                let uv = [u as f32 / 10.0, v as f32 / 10.0];
                let side = backdrop_wave_side(uv, 0.0, wclock, seed, 1.0);
                assert!(
                    (side - 1.0).abs() < 1e-6,
                    "eased=0 uv={uv:?} side={side} (expected ~1.0)"
                );
            }
        }
    }

    /// `backdrop_wave_side` at `eased = 1.0` — the wave has fully passed, so
    /// every UV in [0,1]×[0,1] must be on the new side (~0.0).
    #[test]
    fn backdrop_wave_side_eased_one_all_new() {
        let seed = 42.0;
        let wclock = 0.3;
        for u in 0..=10 {
            for v in 0..=10 {
                let uv = [u as f32 / 10.0, v as f32 / 10.0];
                let side = backdrop_wave_side(uv, 1.0, wclock, seed, 1.0);
                assert!(
                    side.abs() < 1e-6,
                    "eased=1 uv={uv:?} side={side} (expected ~0.0)"
                );
            }
        }
    }

    /// `backdrop_wave_side` at `eased = 0.5` — the wave is mid-transition.
    /// With `flip = 1.0` the left edge (u=0.05) is new (<0.5) and the right
    /// edge (u=0.95) is old (>0.5); with `flip = -1.0` the directions swap.
    #[test]
    fn backdrop_wave_side_eased_half_flip_splits() {
        let seed = 42.0;
        let wclock = 0.3;

        // flip = 1.0: left is new, right is old.
        let left = backdrop_wave_side([0.05, 0.5], 0.5, wclock, seed, 1.0);
        let right = backdrop_wave_side([0.95, 0.5], 0.5, wclock, seed, 1.0);
        assert!(left < 0.5, "flip=1 left side={left} (expected < 0.5)");
        assert!(right > 0.5, "flip=1 right side={right} (expected > 0.5)");

        // flip = -1.0: reversed — left is old, right is new.
        let left_flipped = backdrop_wave_side([0.05, 0.5], 0.5, wclock, seed, -1.0);
        let right_flipped = backdrop_wave_side([0.95, 0.5], 0.5, wclock, seed, -1.0);
        assert!(
            left_flipped > 0.5,
            "flip=-1 left side={left_flipped} (expected > 0.5)"
        );
        assert!(
            right_flipped < 0.5,
            "flip=-1 right side={right_flipped} (expected < 0.5)"
        );
    }

    /// `current_backdrop_wave` returns `None` when no wave has been set.
    #[test]
    fn current_backdrop_wave_empty_when_none() {
        // Ensure the global is empty for this test.
        if let Ok(mut guard) = ACTIVE_WAVE.lock() {
            *guard = None;
        }
        assert!(current_backdrop_wave().is_none());
    }
}
