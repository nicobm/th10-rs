//! `wgpu` 30 renderer for 640×480 command lists: pure Vulkan by default or
//! pure OpenGL/EGL with the `gl` feature.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use wgpu::util::DeviceExt;

use crate::out::drawlist::{Blend, DrawCmd, Recorder, Renderer, TexId, Vertex, Rect};

const FRAME_W: u32 = 640;
const FRAME_H: u32 = 480;

const SHADER: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) fog_color: vec4f,
    @location(3) fog_factor: f32,
}
@vertex fn vs(
    @location(0) pos: vec4f,
    @location(1) uv: vec2f,
    @location(2) col: vec4f,
    @location(3) fog_col: vec4f,
    @location(4) fog_factor: f32,
) -> VsOut {
    var o: VsOut;
    o.pos = pos;
    o.uv = uv;
    // Vertex bytes are BGRA; swap to shader RGBA.
    o.color = vec4f(col.b, col.g, col.r, col.a);
    o.fog_color = vec4f(fog_col.b, fog_col.g, fog_col.r, 1.0);
    o.fog_factor = fog_factor;
    return o;
}
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@fragment fn fs(i: VsOut) -> @location(0) vec4f {
    let sampled = textureSample(t, s, i.uv) * i.color;
    // D3D9 linear vertex fog blends RGB toward D3DRS_FOGCOLOR; alpha is
    // preserved from the textured vertex color.
    let c = vec4f(
        mix(i.fog_color.rgb, sampled.rgb, clamp(i.fog_factor, 0.0, 1.0)),
        sampled.a,
    );
    if c.a < 0.0039 { discard; }
    return c;
}
"#;

const BLIT: &str = r#"
struct VsOut { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@vertex fn vs(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    var o: VsOut;
    o.pos = vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@fragment fn fs(i: VsOut) -> @location(0) vec4f { return textureSample(t, s, i.uv); }
"#;

struct GpuTex {
    width: u32,
    height: u32,
    data: Arc<[u8]>,
    linear: wgpu::BindGroup,
    point: wgpu::BindGroup,
    linear_clamp: wgpu::BindGroup,
    point_clamp: wgpu::BindGroup,
    _tex: wgpu::Texture,
}

struct Pipelines {
    layout: wgpu::BindGroupLayout,
    alpha: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
}

enum BindRef {
    Gpu(usize),
    Temp(usize),
}

struct DrawCall {
    add: bool,
    bind: BindRef,
    point: bool,
    wrap: bool,
    start: u32,
    count: u32,
    scissor: Option<Rect>,
}

pub struct Gfx {
    instance: wgpu::Instance,
    surface: Option<wgpu::Surface<'static>>,
    window: Option<Arc<winit::window::Window>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipelines: Pipelines,
    frame_tex: wgpu::Texture,
    frame_view: wgpu::TextureView,
    frame_bind: wgpu::BindGroup,
    linear_sampler: wgpu::Sampler,
    point_sampler: wgpu::Sampler,
    linear_clamp_sampler: wgpu::Sampler,
    point_clamp_sampler: wgpu::Sampler,
    gpu_textures: Vec<Option<GpuTex>>,
    frames: u64,
    fast_frames: bool,
    dump_path: Option<PathBuf>,
    dump_at_frame: u64,
    exit_after_frames: Option<u64>,
    exit_requested: bool,
    capture_needed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameAction {
    fast_render: bool,
    should_dump: bool,
    exit_now: bool,
}

fn decide_frame_action(
    fast_frames: bool,
    has_dump_path: bool,
    frame_no: u64,
    dump_at_frame: u64,
    exit_after_frames: Option<u64>,
) -> FrameAction {
    let should_dump = has_dump_path && frame_no == dump_at_frame;
    let exit_now = exit_after_frames.is_some_and(|limit| frame_no.saturating_add(1) >= limit);
    FrameAction {
        fast_render: fast_frames,
        should_dump,
        exit_now,
    }
}

/// Select Repeat only when a quad actually samples outside the base texture
/// range (tiled backgrounds / UV scrolling); ordinary sprites clamp so linear
/// filtering cannot bleed the opposite texture border into an edge.
fn quad_needs_wrap(vertices: &[Vertex; 4]) -> bool {
    const EPS: f32 = 1.0e-4;
    vertices.iter().any(|v| {
        v.uv[0] < -EPS || v.uv[0] > 1.0 + EPS || v.uv[1] < -EPS || v.uv[1] > 1.0 + EPS
    })
}

fn extent(w: u32, h: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    }
}

/// Letterboxed 640×480 frame rect `[x, y, w, h]` for a surface of `w`×`h`
/// pixels, rounded/centered on whole pixels like th08-rs `Gfx::frame_rect`.
fn frame_rect_for(w: u32, h: u32) -> [f32; 4] {
    let (wf, hf) = (w as f32, h as f32);
    let scale = (wf / FRAME_W as f32).min(hf / FRAME_H as f32);
    let vw = (FRAME_W as f32 * scale).round();
    let vh = (FRAME_H as f32 * scale).round();
    [
        ((wf - vw) / 2.0).floor(),
        ((hf - vh) / 2.0).floor(),
        vw.max(1.0),
        vh.max(1.0),
    ]
}

fn make_bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

async fn request_device(adapter: &wgpu::Adapter) -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
    Ok(adapter
        .request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await?)
}

/// `GameWindow::InitD3dRendering` backend selection replacement: each binary
/// compiles exactly one graphics backend selected at build time by the
/// mutually exclusive `vulkan` / `gl` Cargo features.
#[cfg(all(feature = "vulkan", not(feature = "gl")))]
fn backend_order() -> [wgpu::Backends; 1] {
    [wgpu::Backends::VULKAN]
}

#[cfg(all(feature = "gl", not(feature = "vulkan")))]
fn backend_order() -> [wgpu::Backends; 1] {
    [wgpu::Backends::GL]
}

#[cfg(all(feature = "vulkan", feature = "gl"))]
fn backend_order() -> [wgpu::Backends; 0] {
    []
}

/// Human-readable graphics backend selected at compile time.
#[cfg(all(feature = "vulkan", not(feature = "gl")))]
pub const VIDEO_BACKEND_NAME: &str = "Vulkan (wgpu)";

/// Human-readable graphics backend selected at compile time.
#[cfg(all(feature = "gl", not(feature = "vulkan")))]
pub const VIDEO_BACKEND_NAME: &str = "OpenGL/EGL (wgpu)";

/// Human-readable graphics backend selected at compile time.
#[cfg(not(any(feature = "vulkan", feature = "gl")))]
pub const VIDEO_BACKEND_NAME: &str = "none";

static VIDEO_ADAPTER_INFO: OnceLock<String> = OnceLock::new();
static VIDEO_INIT_ERROR: OnceLock<String> = OnceLock::new();

/// Adapter details reported by wgpu after the renderer initializes.
#[must_use]
pub fn video_adapter_info() -> Option<&'static str> {
    VIDEO_ADAPTER_INFO.get().map(String::as_str)
}

/// Renderer initialization error, if wgpu backend selection failed.
#[must_use]
pub fn video_init_error() -> Option<&'static str> {
    VIDEO_INIT_ERROR.get().map(String::as_str)
}

fn record_adapter_info(adapter: &wgpu::Adapter) {
    let info = adapter.get_info();
    let _ = VIDEO_ADAPTER_INFO.set(format!(
        "{} ({:?}, driver: {})",
        info.name, info.backend, info.driver
    ));
}

impl Gfx {
    pub async fn new(
        window: Arc<winit::window::Window>,
        display: winit::event_loop::OwnedDisplayHandle,
    ) -> anyhow::Result<Self> {
        let size = window.inner_size();
        let mut chosen = None;
        let mut errors = Vec::new();
        for backend in backend_order() {
            let mut desc =
                wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display.clone()));
            desc.backends = backend;
            let instance = wgpu::Instance::new(desc);
            let surface = match instance.create_surface(window.clone()) {
                Ok(surface) => surface,
                Err(e) => {
                    errors.push(format!("{backend:?} surface: {e}"));
                    continue;
                }
            };
            let adapter = match instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    compatible_surface: Some(&surface),
                    ..Default::default()
                })
                .await
            {
                Ok(adapter) => adapter,
                Err(e) => {
                    errors.push(format!("{backend:?} adapter: {e}"));
                    continue;
                }
            };
            chosen = Some((instance, surface, adapter));
            break;
        }
        let (instance, surface, adapter) = chosen.ok_or_else(|| {
            let message = format!("no usable GPU backend: {}", errors.join("; "));
            let _ = VIDEO_INIT_ERROR.set(message.clone());
            anyhow::anyhow!(message)
        })?;
        let info = adapter.get_info();
        record_adapter_info(&adapter);
        log::info!(
            "adapter: {} ({:?}, {:?})",
            info.name,
            info.backend,
            info.device_type
        );
        let (device, queue) = request_device(&adapter).await?;
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow::anyhow!("surface unsupported"))?;
        let caps = surface.get_capabilities(&adapter);
        for want in [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ] {
            if caps.formats.contains(&want) {
                config.format = want;
                break;
            }
        }
        config.desired_maximum_frame_latency = 1;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let frame_format = wgpu::TextureFormat::Rgba8Unorm;
        let frame_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("th10 frame"),
            size: extent(FRAME_W, FRAME_H),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: frame_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let frame_view = frame_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let point_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        // Sprites whose UVs stay inside [0,1] must clamp at texture borders:
        // with linear filtering + Repeat, the first/last row bleeds across
        // the opposite edge (visible as a one-pixel bar above dialogue
        // portraits). Tiled/scrolling quads with UVs beyond [0,1] keep Repeat.
        let linear_clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let point_clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let make_pipe = |add: bool| {
            let blend = if add {
                Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                })
            } else {
                Some(wgpu::BlendState::ALPHA_BLENDING)
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x4,
                            1 => Float32x2,
                            2 => Unorm8x4,
                            3 => Unorm8x4,
                            4 => Float32
                        ],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: frame_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let alpha = make_pipe(false);
        let add = make_pipe(true);

        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(BLIT.into()),
        });
        let blit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        // Linear presentation scaling matches the original D3D9 fullscreen
        // presentation without hard nearest/sharp-bilinear stair steps at
        // non-integer window scales such as 640x480 -> 1920x1080.
        let frame_bind = make_bind(&device, &blit_layout, &frame_view, &linear_clamp_sampler);
        let white_tex = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: None,
                size: extent(1, 1),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[255u8, 255, 255, 255],
        );
        let white_view = white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let white_linear = make_bind(&device, &layout, &white_view, &linear_sampler);
        let white_point = make_bind(&device, &layout, &white_view, &point_sampler);
        let white_linear_clamp =
            make_bind(&device, &layout, &white_view, &linear_clamp_sampler);
        let white_point_clamp =
            make_bind(&device, &layout, &white_view, &point_clamp_sampler);
        let white = GpuTex {
            width: 1,
            height: 1,
            data: Arc::from([255u8, 255, 255, 255]),
            linear: white_linear,
            point: white_point,
            linear_clamp: white_linear_clamp,
            point_clamp: white_point_clamp,
            _tex: white_tex,
        };

        let fast_frames = crate::settings::env_bool("TH10_FAST_FRAMES");
        let dump_path = crate::settings::env("TH10_DUMP_FRAME").map(PathBuf::from);
        let dump_at_frame =
            crate::settings::env_parse::<u64>("TH10_DUMP_AT_FRAME").unwrap_or(120);
        let exit_after_frames = crate::settings::env_parse::<u64>("TH10_EXIT_AFTER_FRAMES");

        Ok(Self {
            instance,
            surface: Some(surface),
            window: Some(window),
            device,
            queue,
            config,
            pipelines: Pipelines {
                layout,
                alpha,
                add,
                blit,
            },
            frame_tex,
            frame_view,
            frame_bind,
            linear_sampler,
            point_sampler,
            linear_clamp_sampler,
            point_clamp_sampler,
            gpu_textures: vec![Some(white)],
            frames: 0,
            fast_frames,
            dump_path,
            dump_at_frame,
            exit_after_frames,
            exit_requested: false,
            capture_needed: false,
        })
    }

    /// When fast-forwarding, tell the renderer whether this logical frame
    /// needs its GPU output because the app will read back the frame texture
    /// (capture request, BMP snapshot, or `TH10_SHOT`). Ordinary fast frames
    /// skip scene rendering and swapchain work entirely.
    pub fn set_capture_needed(&mut self, needed: bool) {
        self.capture_needed = needed;
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn frame_count(&self) -> u64 {
        self.frames
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 || (w, h) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        if let Some(s) = &self.surface {
            s.configure(&self.device, &self.config);
        }
    }

    fn sync_textures(&mut self, rec: &Recorder) {
        while self.gpu_textures.len() < rec.textures.len() {
            self.gpu_textures.push(None);
        }
        for (i, data) in rec.textures.iter().enumerate() {
            let needs = match &self.gpu_textures[i] {
                Some(t) => !Arc::ptr_eq(&t.data, &data.rgba) || t.width != data.width || t.height != data.height,
                None => true,
            };
            if !needs {
                continue;
            }
            let tex = self.device.create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: data.label.as_deref(),
                    size: extent(data.width.max(1), data.height.max(1)),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &data.rgba,
            );
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let linear = make_bind(&self.device, &self.pipelines.layout, &view, &self.linear_sampler);
            let point = make_bind(&self.device, &self.pipelines.layout, &view, &self.point_sampler);
            let linear_clamp = make_bind(
                &self.device,
                &self.pipelines.layout,
                &view,
                &self.linear_clamp_sampler,
            );
            let point_clamp = make_bind(
                &self.device,
                &self.pipelines.layout,
                &view,
                &self.point_clamp_sampler,
            );
            self.gpu_textures[i] = Some(GpuTex {
                width: data.width,
                height: data.height,
                data: data.rgba.clone(),
                linear,
                point,
                linear_clamp,
                point_clamp,
                _tex: tex,
            });
        }
    }

    fn encode_blit(&self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        let [vx, vy, vw, vh] = frame_rect_for(self.config.width, self.config.height);
        pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
        pass.set_pipeline(&self.pipelines.blit);
        pass.set_bind_group(0, &self.frame_bind, &[]);
        pass.draw(0..3, 0..1);
    }

    fn blit_to_surface(&mut self) {
        let Some(surface) = self.surface.as_ref() else {
            return;
        };
        use wgpu::CurrentSurfaceTexture as T;
        let frame = match surface.get_current_texture() {
            T::Success(f) | T::Suboptimal(f) => f,
            T::Outdated => {
                surface.configure(&self.device, &self.config);
                return;
            }
            T::Lost => {
                self.surface = None;
                if let Some(w) = self.window.clone()
                    && let Ok(s) = self.instance.create_surface(w)
                {
                    s.configure(&self.device, &self.config);
                    self.surface = Some(s);
                }
                return;
            }
            T::Timeout | T::Occluded | T::Validation => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.encode_blit(&mut enc, &view);
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
    }

    fn read_texture(
        &self,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> anyhow::Result<image::RgbaImage> {
        let width = width.max(1);
        let height = height.max(1);
        let row = (width * 4).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("th10 capture"),
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            extent(width, height),
        );
        self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let mapped = buf
            .slice(..)
            .get_mapped_range()
            .map_err(|e| anyhow::anyhow!("capture map: {e}"))?;
        let row_bytes = (width * 4) as usize;
        let mut data = Vec::with_capacity(row_bytes * height as usize);
        for row_index in 0..height as usize {
            let start = row_index * row as usize;
            data.extend_from_slice(&mapped[start..start + row_bytes]);
        }
        drop(mapped);
        buf.unmap();
        if matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for px in data.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        image::RgbaImage::from_raw(width, height, data)
            .ok_or_else(|| anyhow::anyhow!("capture size mismatch"))
    }

    /// Reads back the last rendered 640x480 frame as RGBA8.
    pub fn read_frame(&self) -> anyhow::Result<image::RgbaImage> {
        self.read_texture(
            &self.frame_tex,
            FRAME_W,
            FRAME_H,
            wgpu::TextureFormat::Rgba8Unorm,
        )
    }

    fn dump_frame(&self, texture: &wgpu::Texture) {
        let Some(path) = self.dump_path.as_deref() else {
            return;
        };
        let width = self.config.width.max(1);
        let height = self.config.height.max(1);
        match self.read_texture(texture, width, height, self.config.format) {
            Ok(image) => {
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let _ = fs::create_dir_all(parent);
                }
                let is_png = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));
                let saved = if is_png {
                    image.save(path).map_err(anyhow::Error::from)
                } else {
                    fs::write(path, image.into_raw()).map_err(anyhow::Error::from)
                };
                if let Err(e) = saved {
                    log::error!("dump frame {}: {e}", path.display());
                }
            }
            Err(e) => log::error!("dump frame {}: {e:#}", path.display()),
        }
    }

}

impl Renderer for Gfx {
    fn render(&mut self, rec: &Recorder) -> anyhow::Result<()> {
        let frame_no = self.frames;
        self.frames = frame_no.saturating_add(1);
        let action = decide_frame_action(
            self.fast_frames,
            self.dump_path.is_some(),
            frame_no,
            self.dump_at_frame,
            self.exit_after_frames,
        );
        if action.fast_render && !action.should_dump && !self.capture_needed {
            if action.exit_now {
                self.exit_requested = true;
            }
            return Ok(());
        }
        self.sync_textures(rec);
        let mut verts: Vec<Vertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut calls: Vec<DrawCall> = Vec::new();
        let mut scissor: Option<Rect> = None;
        let mut temp_texs: Vec<wgpu::Texture> = Vec::new();
        let mut temp_binds: Vec<wgpu::BindGroup> = Vec::new();
        let quad_indices = |base: u32| [base, base + 1, base + 2, base + 1, base + 2, base + 3];

        for cmd in &rec.cmds {
            match cmd {
                DrawCmd::Clear { rect, color } => {
                    let c = *color;
                    let v = [
                        Vertex::screen(rect.x, rect.y, 0.0, 0.0, 0.0, c),
                        Vertex::screen(rect.x + rect.w, rect.y, 0.0, 1.0, 0.0, c),
                        Vertex::screen(rect.x, rect.y + rect.h, 0.0, 0.0, 1.0, c),
                        Vertex::screen(rect.x + rect.w, rect.y + rect.h, 0.0, 1.0, 1.0, c),
                    ];
                    let base = verts.len() as u32;
                    let start = indices.len() as u32;
                    verts.extend(v);
                    indices.extend(quad_indices(base));
                    calls.push(DrawCall {
                        add: false,
                        bind: BindRef::Gpu(0),
                        point: false,
                        wrap: false,
                        start,
                        count: 6,
                        scissor,
                    });
                }
                DrawCmd::Quad {
                    texture,
                    vertices,
                    blend,
                    point_filter,
                } => {
                    let tex = texture.map_or(0, TexId::index);
                    if tex >= self.gpu_textures.len() || self.gpu_textures[tex].is_none() {
                        continue;
                    }
                    let base = verts.len() as u32;
                    let start = indices.len() as u32;
                    verts.extend_from_slice(vertices);
                    indices.extend(quad_indices(base));
                    let add = *blend == Blend::Add;
                    let wrap = quad_needs_wrap(vertices);
                    calls.push(DrawCall {
                        add,
                        bind: BindRef::Gpu(tex),
                        point: *point_filter,
                        wrap,
                        start,
                        count: 6,
                        scissor,
                    });
                }
                DrawCmd::Text {
                    x,
                    y,
                    text,
                    color,
                    scale,
                } => {
                    let Some((w, h, rgba)) =
                        crate::render::text::rasterize(text, 16.0 * *scale)
                    else {
                        continue;
                    };
                    let tex = self.device.create_texture_with_data(
                        &self.queue,
                        &wgpu::TextureDescriptor {
                            label: Some("th10 text"),
                            size: extent(w, h),
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8Unorm,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING
                                | wgpu::TextureUsages::COPY_DST,
                            view_formats: &[],
                        },
                        wgpu::util::TextureDataOrder::LayerMajor,
                        &rgba,
                    );
                    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                    let bind = make_bind(
                        &self.device,
                        &self.pipelines.layout,
                        &view,
                        &self.linear_clamp_sampler,
                    );
                    let wf = w as f32;
                    let hf = h as f32;
                    let v = [
                        Vertex::screen(*x, *y, 0.0, 0.0, 0.0, *color),
                        Vertex::screen(*x + wf, *y, 0.0, 1.0, 0.0, *color),
                        Vertex::screen(*x, *y + hf, 0.0, 0.0, 1.0, *color),
                        Vertex::screen(*x + wf, *y + hf, 0.0, 1.0, 1.0, *color),
                    ];
                    let base = verts.len() as u32;
                    let start = indices.len() as u32;
                    verts.extend(v);
                    indices.extend(quad_indices(base));
                    temp_texs.push(tex);
                    temp_binds.push(bind);
                    calls.push(DrawCall {
                        add: false,
                        bind: BindRef::Temp(temp_binds.len() - 1),
                        point: false,
                        wrap: false,
                        start,
                        count: 6,
                        scissor,
                    });
                }
                DrawCmd::Scissor(rect) => {
                    scissor = *rect;
                }
            }
        }

        let vb = if verts.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("th10 verts"),
                        contents: bytemuck::cast_slice(&verts),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
            )
        };
        let ib = if indices.is_empty() {
            None
        } else {
            Some(
                self.device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("th10 indices"),
                        contents: bytemuck::cast_slice(&indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
            )
        };

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let clear = rec.clear_color;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("th10 frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.frame_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear[2]) / 255.0,
                            g: f64::from(clear[1]) / 255.0,
                            b: f64::from(clear[0]) / 255.0,
                            a: f64::from(clear[3]) / 255.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let (Some(vb), Some(ib)) = (&vb, &ib) {
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                for call in calls {
                    if let Some(rect) = call.scissor {
                        let x = rect.x.max(0.0) as u32;
                        let y = rect.y.max(0.0) as u32;
                        let w = (rect.x + rect.w).clamp(0.0, 640.0) as u32;
                        let h = (rect.y + rect.h).clamp(0.0, 480.0) as u32;
                        pass.set_scissor_rect(x.min(640), y.min(480), w.saturating_sub(x).max(1), h.saturating_sub(y).max(1));
                    } else {
                        pass.set_scissor_rect(0, 0, 640, 480);
                    }
                    pass.set_pipeline(if call.add {
                        &self.pipelines.add
                    } else {
                        &self.pipelines.alpha
                    });
                    match call.bind {
                        BindRef::Gpu(i) => {
                            if let Some(Some(t)) = self.gpu_textures.get(i) {
                                let bind = match (call.point, call.wrap) {
                                    (true, true) => &t.point,
                                    (true, false) => &t.point_clamp,
                                    (false, true) => &t.linear,
                                    (false, false) => &t.linear_clamp,
                                };
                                pass.set_bind_group(0, bind, &[]);
                            }
                        }
                        BindRef::Temp(i) => pass.set_bind_group(0, &temp_binds[i], &[]),
                    }
                    pass.draw_indexed(call.start..call.start + call.count, 0, 0..1);
                }
            }
        }
        self.queue.submit([enc.finish()]);
        drop(temp_texs);
        drop(temp_binds);
        if action.fast_render {
            if action.should_dump {
                let width = self.config.width.max(1);
                let height = self.config.height.max(1);
                let offscreen = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("th10-dump-offscreen"),
                    size: extent(width, height),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.config.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = offscreen.create_view(&wgpu::TextureViewDescriptor::default());
                let mut enc = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                self.encode_blit(&mut enc, &view);
                self.queue.submit([enc.finish()]);
                self.dump_frame(&offscreen);
            }
        } else {
            self.blit_to_surface();
        }
        if action.exit_now {
            self.exit_requested = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "vulkan", not(feature = "gl")))]
    #[test]
    fn backend_order_is_vulkan_only() {
        assert_eq!(backend_order(), [wgpu::Backends::VULKAN]);
    }

    #[cfg(all(feature = "gl", not(feature = "vulkan")))]
    #[test]
    fn backend_order_is_gl_only() {
        assert_eq!(backend_order(), [wgpu::Backends::GL]);
    }

    fn quad(uv0: [f32; 2], uv1: [f32; 2]) -> [Vertex; 4] {
        [
            Vertex::screen(0.0, 0.0, 0.0, uv0[0], uv0[1], [0; 4]),
            Vertex::screen(1.0, 0.0, 0.0, uv1[0], uv0[1], [0; 4]),
            Vertex::screen(0.0, 1.0, 0.0, uv0[0], uv1[1], [0; 4]),
            Vertex::screen(1.0, 1.0, 0.0, uv1[0], uv1[1], [0; 4]),
        ]
    }

    #[test]
    fn frame_rect_rounds_and_centers_on_whole_pixels() {
        assert_eq!(frame_rect_for(640, 480), [0.0, 0.0, 640.0, 480.0]);
        assert_eq!(frame_rect_for(1024, 768), [0.0, 0.0, 1024.0, 768.0]);
        assert_eq!(frame_rect_for(1920, 1080), [240.0, 0.0, 1440.0, 1080.0]);
        assert_eq!(frame_rect_for(1366, 768), [171.0, 0.0, 1024.0, 768.0]);
    }

    #[test]
    fn sprite_uvs_clamp_but_tiled_uvs_wrap() {
        assert!(!quad_needs_wrap(&quad([0.0, 0.0], [1.0, 1.0])));
        assert!(!quad_needs_wrap(&quad([0.25, 0.5], [0.75, 0.9])));
        assert!(quad_needs_wrap(&quad([0.0, 0.0], [1.996, 0.996])));
        assert!(quad_needs_wrap(&quad([-0.1, 0.0], [0.9, 1.0])));
    }

    #[test]
    fn dump_and_exit_frame_actions_follow_logical_frame_number() {
        assert_eq!(
            decide_frame_action(true, true, 0, 0, None),
            FrameAction {
                fast_render: true,
                should_dump: true,
                exit_now: false
            }
        );
        assert_eq!(
            decide_frame_action(true, true, 1, 0, Some(3)),
            FrameAction {
                fast_render: true,
                should_dump: false,
                exit_now: false
            }
        );
        assert_eq!(
            decide_frame_action(true, true, 2, 0, Some(3)),
            FrameAction {
                fast_render: true,
                should_dump: false,
                exit_now: true
            }
        );
        // Non-fast renders keep the swapchain path even when dump is set.
        assert!(!decide_frame_action(false, true, 0, 0, None).fast_render);
        // No dump path configured means the dump frame never triggers.
        assert!(!decide_frame_action(true, false, 0, 0, None).should_dump);
    }
}
