use bytemuck::{Pod, Zeroable};
use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Wrap,
};
use shared_abi::{RenderFrame, RgbaColor};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

const ATLAS_SIZE: u32 = 1024;
const MODE_SOLID: u32 = 0;
const MODE_GLYPH_MASK: u32 = 1;
const MODE_GLYPH_COLOR: u32 = 2;

#[derive(Debug, Clone, Copy)]
pub struct AndroidWindowPtr {
    raw: NonNull<c_void>,
}

unsafe impl Send for AndroidWindowPtr {}
unsafe impl Sync for AndroidWindowPtr {}

impl AndroidWindowPtr {
    /// # Safety
    /// Caller must transfer an owned `ANativeWindow*` reference (acquired via
    /// `ANativeWindow_fromSurface` or `ANativeWindow_acquire`).
    pub unsafe fn from_raw(ptr: *mut c_void) -> Option<Self> {
        NonNull::new(ptr).map(|raw| Self { raw })
    }

    pub fn as_ptr(self) -> *mut c_void {
        self.raw.as_ptr()
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
    mode: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ScreenUniform {
    screen_size: [f32; 2],
    _pad: [f32; 2],
}

#[derive(Debug, Clone, Copy)]
struct CachedGlyph {
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    size: [f32; 2],
    offset: [f32; 2],
    is_color: bool,
}

struct ShelfAtlas {
    width: u32,
    height: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    entries: HashMap<CacheKey, CachedGlyph>,
}

impl ShelfAtlas {
    #[allow(dead_code)]
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            cursor_x: 1,
            cursor_y: 1,
            row_height: 0,
            entries: HashMap::new(),
        }
    }

    fn clear(&mut self) {
        self.cursor_x = 1;
        self.cursor_y = 1;
        self.row_height = 0;
        self.entries.clear();
    }

    fn allocate(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 || w + 2 > self.width || h + 2 > self.height {
            return None;
        }
        if self.cursor_x + w + 1 > self.width {
            self.cursor_x = 1;
            self.cursor_y += self.row_height + 1;
            self.row_height = 0;
        }
        if self.cursor_y + h + 1 > self.height {
            return None;
        }
        let pos = (self.cursor_x, self.cursor_y);
        self.cursor_x += w + 1;
        self.row_height = self.row_height.max(h);
        Some(pos)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SelectionCoords {
    pub start_x: f32,
    pub start_y: f32,
    pub end_x: f32,
    pub end_y: f32,
    pub active: bool,
    pub caret_x: f32,
    pub caret_y: f32,
    pub caret_h: f32,
    pub caret_valid: bool,
}

enum RenderCommand {
    AttachAndroidWindow {
        window: AndroidWindowPtr,
        width: u32,
        height: u32,
    },
    Resize {
        width: u32,
        height: u32,
    },
    SetFocused(bool),
    LoadFont(Vec<u8>),
    Render(RenderFrame),
    DetachSurface(Arc<(Mutex<bool>, Condvar)>),
    Shutdown(Arc<(Mutex<bool>, Condvar)>),
}

#[derive(Clone, Default)]
pub struct HitTestLine {
    pub doc_line: usize,
    pub y_top: f32,
    pub row_count: usize,
    pub text: String,
}

#[derive(Clone, Default)]
pub struct HitTestSnapshot {
    pub lines: Vec<HitTestLine>,
    pub text_origin_x: f32,
    pub font_size: f32,
    pub line_height: f32,
    pub wrap_width: Option<f32>,
    pub total_content_height: f32,
}

impl HitTestSnapshot {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        if self.lines.is_empty() || self.line_height <= 0.0 {
            return None;
        }
        let target = if y < self.lines[0].y_top {
            &self.lines[0]
        } else {
            self.lines
                .iter()
                .find(|l| {
                    let bottom = l.y_top + (l.row_count.max(1) as f32) * self.line_height;
                    y >= l.y_top && y < bottom
                })
                .unwrap_or_else(|| self.lines.last().expect("non-empty"))
        };

        let rel_x = (x - self.text_origin_x).max(0.0);
        let local_row = (((y - target.y_top).max(0.0)) / self.line_height).floor() as usize;
        let clamped_row = local_row.min(target.row_count.saturating_sub(1));
        let byte_col = hit_test_wrapped_line_byte_col(
            &target.text,
            self.font_size,
            self.line_height,
            self.wrap_width,
            clamped_row,
            rel_x,
        );
        Some((target.doc_line, byte_col))
    }
}

pub struct RenderEngine {
    sender: Sender<RenderCommand>,
    selection_coords: Arc<Mutex<SelectionCoords>>,
    hit_test_snapshot: Arc<Mutex<HitTestSnapshot>>,
    custom_fonts: Arc<Mutex<Vec<Vec<u8>>>>,
    thread: Option<JoinHandle<()>>,
}

impl RenderEngine {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        let selection_coords = Arc::new(Mutex::new(SelectionCoords::default()));
        let hit_test_snapshot = Arc::new(Mutex::new(HitTestSnapshot::default()));
        let custom_fonts = Arc::new(Mutex::new(Vec::new()));
        let sel_clone = Arc::clone(&selection_coords);
        let hit_clone = Arc::clone(&hit_test_snapshot);
        let thread = thread::Builder::new()
            .name("devsuite-render".to_owned())
            .spawn(move || render_loop(receiver, sel_clone, hit_clone))
            .expect("failed to spawn render thread");
        Self {
            sender,
            selection_coords,
            hit_test_snapshot,
            custom_fonts,
            thread: Some(thread),
        }
    }

    pub fn load_font_bytes(&self, bytes: Vec<u8>) {
        self.custom_fonts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(bytes.clone());
        let _ = self.sender.send(RenderCommand::LoadFont(bytes));
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let fonts_to_load = {
            let fonts = self
                .custom_fonts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fonts.is_empty() {
                None
            } else {
                HIT_TEST_LOADED_FONTS.with(|count| {
                    let loaded = count.get();
                    if loaded < fonts.len() {
                        count.set(fonts.len());
                        Some(fonts[loaded..].to_vec())
                    } else {
                        None
                    }
                })
            }
        };
        if let Some(new_fonts) = fonts_to_load {
            HIT_TEST_FONT_SYSTEM.with(|fs_cell| {
                let mut fs = fs_cell.borrow_mut();
                for font_bytes in new_fonts {
                    fs.db_mut().load_font_data(font_bytes);
                }
            });
        }
        let snap = self
            .hit_test_snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snap.hit_test(x, y)
    }

    pub fn total_content_height(&self) -> Option<f32> {
        let snap = self
            .hit_test_snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snap.total_content_height > 0.0 {
            Some(snap.total_content_height)
        } else {
            None
        }
    }

    pub fn selection_coords(&self) -> SelectionCoords {
        *self
            .selection_coords
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn attach_android_window(&self, window: AndroidWindowPtr, width: u32, height: u32) {
        let _ = self.sender.send(RenderCommand::AttachAndroidWindow {
            window,
            width,
            height,
        });
    }

    pub fn resize(&self, width: u32, height: u32) {
        let _ = self.sender.send(RenderCommand::Resize { width, height });
    }

    pub fn set_focused(&self, focused: bool) {
        let _ = self.sender.send(RenderCommand::SetFocused(focused));
    }

    pub fn submit_frame(&self, frame: RenderFrame) {
        let _ = self.sender.send(RenderCommand::Render(frame));
    }

    pub fn detach_surface_sync(&self) {
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        if self
            .sender
            .send(RenderCommand::DetachSurface(Arc::clone(&signal)))
            .is_ok()
        {
            let (lock, cvar) = &*signal;
            let mut done = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*done {
                done = cvar
                    .wait(done)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }
}

impl Default for RenderEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RenderEngine {
    fn drop(&mut self) {
        let signal = Arc::new((Mutex::new(false), Condvar::new()));
        if self
            .sender
            .send(RenderCommand::Shutdown(Arc::clone(&signal)))
            .is_ok()
        {
            let (lock, cvar) = &*signal;
            let mut done = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*done {
                done = cvar
                    .wait(done)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct ShapedLineKey {
    text: String,
    font_size_bits: u32,
    line_height_bits: u32,
    wrap_width_bits: u32,
}

const MAX_SHAPED_CACHE: usize = 512;

struct NativeWindowGuard(Option<AndroidWindowPtr>);

impl Drop for NativeWindowGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(window) = self.0.take() {
            unsafe {
                ndk_sys::ANativeWindow_release(window.as_ptr().cast());
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            self.0 = None;
        }
    }
}

struct GpuSurfaceState {
    // Field drop order is declaration order: drop `surface` and `device`
    // before releasing `ANativeWindow` via `NativeWindowGuard`.
    surface: wgpu::Surface<'static>,
    pipeline: wgpu::RenderPipeline,
    screen_bind_group: wgpu::BindGroup,
    screen_buffer: wgpu::Buffer,
    atlas_bind_group: wgpu::BindGroup,
    atlas_texture: wgpu::Texture,
    queue: wgpu::Queue,
    device: wgpu::Device,
    #[allow(dead_code)]
    instance: wgpu::Instance,
    config: wgpu::SurfaceConfiguration,
    atlas: ShelfAtlas,
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    fg_vertices: Vec<Vertex>,
    fg_indices: Vec<u32>,
    shaped_cache: HashMap<ShapedLineKey, Buffer>,
    cached_text_key: u64,
    cached_line_layouts: Vec<(usize, f32, usize)>,
    cached_gutter_vertices: Vec<Vertex>,
    cached_gutter_indices: Vec<u32>,
    cached_fg_vertices: Vec<Vertex>,
    cached_fg_indices: Vec<u32>,
    cached_byte_pos_maps: Vec<HashMap<usize, (f32, f32)>>,
    cached_line_ends: Vec<(f32, f32)>,
    _window: NativeWindowGuard,
}

fn create_font_system() -> FontSystem {
    #[allow(unused_mut)]
    let mut font_system = FontSystem::new();
    #[cfg(target_os = "android")]
    {
        const ANDROID_FONT_PATHS: &[&str] = &[
            "/system/fonts/DroidSansMono.ttf",
            "/system/fonts/NotoSansMono-Regular.ttf",
            "/system/fonts/RobotoMono-Regular.ttf",
            "/system/fonts/Roboto-Regular.ttf",
            "/system/fonts/NotoColorEmoji.ttf",
        ];
        for path in ANDROID_FONT_PATHS {
            let _ = font_system.db_mut().load_font_file(path);
        }
    }
    font_system
}

fn render_loop(
    receiver: Receiver<RenderCommand>,
    selection_coords: Arc<Mutex<SelectionCoords>>,
    hit_test_snapshot: Arc<Mutex<HitTestSnapshot>>,
) {
    const BLINK_INTERVAL: Duration = Duration::from_millis(530);

    let mut font_system = create_font_system();
    let mut swash_cache = SwashCache::new();
    let mut gpu: Option<GpuSurfaceState> = None;
    let mut latest_frame: Option<RenderFrame> = None;
    let mut is_focused = false;
    let mut cursor_visible = false;
    let mut last_blink = Instant::now();
    let mut last_cursor_pos: Option<(Option<usize>, usize)> = None;

    loop {
        let mut pending = Vec::new();
        match receiver.recv_timeout(BLINK_INTERVAL) {
            Ok(cmd) => {
                pending.push(cmd);
                while let Ok(next) = receiver.try_recv() {
                    pending.push(next);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let mut should_draw = false;
        for item in pending {
            match item {
                RenderCommand::AttachAndroidWindow {
                    window,
                    width,
                    height,
                } => {
                    drop(gpu.take());
                    gpu = init_android_gpu(window, width.max(1), height.max(1));
                    cursor_visible = is_focused;
                    last_blink = Instant::now();
                    should_draw = true;
                }
                RenderCommand::Resize { width, height } => {
                    if let Some(state) = gpu.as_mut() {
                        let w = width.max(1);
                        let h = height.max(1);
                        if state.config.width != w || state.config.height != h {
                            state.config.width = w;
                            state.config.height = h;
                            state.surface.configure(&state.device, &state.config);
                            should_draw = true;
                        }
                    }
                }
                RenderCommand::SetFocused(focused) => {
                    is_focused = focused;
                    cursor_visible = focused;
                    last_blink = Instant::now();
                    should_draw = true;
                }
                RenderCommand::LoadFont(bytes) => {
                    font_system.db_mut().load_font_data(bytes);
                    if let Some(state) = gpu.as_mut() {
                        state.shaped_cache.clear();
                        state.cached_text_key = 0;
                    }
                    should_draw = true;
                }
                RenderCommand::Render(frame) => {
                    let cur_pos = (frame.cursor_line, frame.cursor_byte_in_line);
                    if last_cursor_pos != Some(cur_pos) {
                        last_cursor_pos = Some(cur_pos);
                        cursor_visible = is_focused;
                        last_blink = Instant::now();
                    }
                    latest_frame = Some(frame);
                    should_draw = true;
                }
                RenderCommand::DetachSurface(signal) => {
                    drop(gpu.take());
                    notify_signal(&signal);
                }
                RenderCommand::Shutdown(signal) => {
                    drop(gpu.take());
                    notify_signal(&signal);
                    return;
                }
            }
        }

        if !should_draw
            && is_focused
            && last_blink.elapsed() >= BLINK_INTERVAL
            && latest_frame.as_ref().is_some_and(|f| f.cursor_line.is_some())
        {
            cursor_visible = !cursor_visible;
            last_blink = Instant::now();
            should_draw = true;
        }

        if should_draw {
            if let (Some(state), Some(frame)) = (gpu.as_mut(), latest_frame.as_ref()) {
                let (coords, snapshot) = draw_frame(
                    state,
                    &mut font_system,
                    &mut swash_cache,
                    frame,
                    cursor_visible,
                );
                *selection_coords
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = coords;
                if let Some(snap) = snapshot {
                    *hit_test_snapshot
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = snap;
                }
            }
        }
    }
}

fn notify_signal(signal: &Arc<(Mutex<bool>, Condvar)>) {
    let (lock, cvar) = &**signal;
    let mut done = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *done = true;
    cvar.notify_all();
}

#[cfg(target_os = "android")]
fn init_android_gpu(
    window: AndroidWindowPtr,
    width: u32,
    height: u32,
) -> Option<GpuSurfaceState> {
    use raw_window_handle::{
        AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
    };

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
        ..Default::default()
    });

    let non_null = NonNull::new(window.as_ptr())?;
    let raw_window = RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(non_null));
    let raw_display = RawDisplayHandle::Android(raw_window_handle::AndroidDisplayHandle::new());

    let surface = unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: raw_display,
                raw_window_handle: raw_window,
            })
            .ok()?
    };

    build_gpu_state(instance, surface, width, height, Some(window))
}

#[cfg(not(target_os = "android"))]
fn init_android_gpu(
    window: AndroidWindowPtr,
    _width: u32,
    _height: u32,
) -> Option<GpuSurfaceState> {
    let _ = window;
    None
}

#[allow(dead_code)]
fn build_gpu_state(
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    width: u32,
    height: u32,
    window: Option<AndroidWindowPtr>,
) -> Option<GpuSurfaceState> {
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
    }))?;

    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).ok()?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .unwrap_or(caps.formats[0]);

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("devsuite-quad-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
    });

    let screen_uniform = ScreenUniform {
        screen_size: [width as f32, height as f32],
        _pad: [0.0, 0.0],
    };
    let screen_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("screen-uniform"),
        contents: bytemuck::bytes_of(&screen_uniform),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let screen_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("screen-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let screen_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("screen-bg"),
        layout: &screen_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: screen_buffer.as_entire_binding(),
        }],
    });

    let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glyph-atlas"),
        size: wgpu::Extent3d {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("atlas-bgl"),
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
    let atlas_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("atlas-bg"),
        layout: &atlas_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&atlas_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&atlas_sampler),
            },
        ],
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("devsuite-pipeline-layout"),
        bind_group_layouts: &[&screen_bgl, &atlas_bgl],
        push_constant_ranges: &[],
    });

    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("devsuite-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        offset: 0,
                        shader_location: 0,
                        format: wgpu::VertexFormat::Float32x2,
                    },
                    wgpu::VertexAttribute {
                        offset: 8,
                        shader_location: 1,
                        format: wgpu::VertexFormat::Float32x2,
                    },
                    wgpu::VertexAttribute {
                        offset: 16,
                        shader_location: 2,
                        format: wgpu::VertexFormat::Float32x4,
                    },
                    wgpu::VertexAttribute {
                        offset: 32,
                        shader_location: 3,
                        format: wgpu::VertexFormat::Uint32,
                    },
                ],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    Some(GpuSurfaceState {
        surface,
        pipeline,
        screen_bind_group,
        screen_buffer,
        atlas_bind_group,
        atlas_texture,
        queue,
        device,
        instance,
        config,
        atlas: ShelfAtlas::new(ATLAS_SIZE, ATLAS_SIZE),
        vertices: Vec::with_capacity(2048),
        indices: Vec::with_capacity(3072),
        fg_vertices: Vec::with_capacity(2048),
        fg_indices: Vec::with_capacity(3072),
        shaped_cache: HashMap::with_capacity(256),
        cached_text_key: 0,
        cached_line_layouts: Vec::new(),
        cached_gutter_vertices: Vec::new(),
        cached_gutter_indices: Vec::new(),
        cached_fg_vertices: Vec::new(),
        cached_fg_indices: Vec::new(),
        cached_byte_pos_maps: Vec::new(),
        cached_line_ends: Vec::new(),
        _window: NativeWindowGuard(window),
    })
}

fn push_quad(
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    color: [f32; 4],
    mode: u32,
) {
    let base = vertices.len() as u32;
    vertices.extend_from_slice(&[
        Vertex {
            pos: [x, y],
            uv: [uv_min[0], uv_min[1]],
            color,
            mode,
        },
        Vertex {
            pos: [x + w, y],
            uv: [uv_max[0], uv_min[1]],
            color,
            mode,
        },
        Vertex {
            pos: [x + w, y + h],
            uv: [uv_max[0], uv_max[1]],
            color,
            mode,
        },
        Vertex {
            pos: [x, y + h],
            uv: [uv_min[0], uv_max[1]],
            color,
            mode,
        },
    ]);
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

fn compute_frame_text_key(frame: &RenderFrame, screen_w: f32, screen_h: f32) -> u64 {
    let mut h = DefaultHasher::new();
    screen_w.to_bits().hash(&mut h);
    screen_h.to_bits().hash(&mut h);
    frame.scroll_x.to_bits().hash(&mut h);
    frame.scroll_y.to_bits().hash(&mut h);
    frame.font_size.to_bits().hash(&mut h);
    frame.line_height.to_bits().hash(&mut h);
    frame.soft_wrap.hash(&mut h);
    frame.gutter_width.to_bits().hash(&mut h);
    frame.content_y_offset.map(f32::to_bits).hash(&mut h);
    frame.first_visible_line.hash(&mut h);
    frame.default_text.r.hash(&mut h);
    frame.default_text.g.hash(&mut h);
    frame.default_text.b.hash(&mut h);
    frame.default_text.a.hash(&mut h);
    frame.gutter_text.r.hash(&mut h);
    frame.gutter_text.g.hash(&mut h);
    frame.gutter_text.b.hash(&mut h);
    frame.gutter_text.a.hash(&mut h);
    frame.lines.len().hash(&mut h);
    for line in &frame.lines {
        line.line_number.hash(&mut h);
        line.text.hash(&mut h);
        line.spans.len().hash(&mut h);
        for span in &line.spans {
            span.start_byte.hash(&mut h);
            span.end_byte.hash(&mut h);
            span.color.r.hash(&mut h);
            span.color.g.hash(&mut h);
            span.color.b.hash(&mut h);
            span.color.a.hash(&mut h);
        }
    }
    frame.folds.len().hash(&mut h);
    for fold in &frame.folds {
        fold.line.hash(&mut h);
        fold.is_folded.hash(&mut h);
    }
    h.finish()
}

fn draw_frame(
    state: &mut GpuSurfaceState,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    frame: &RenderFrame,
    cursor_visible: bool,
) -> (SelectionCoords, Option<HitTestSnapshot>) {
    let mut sel_coords = SelectionCoords::default();
    let output = match state.surface.get_current_texture() {
        Ok(tex) => tex,
        Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
            state.surface.configure(&state.device, &state.config);
            return (sel_coords, None);
        }
        Err(_) => return (sel_coords, None),
    };

    let screen_w = state.config.width as f32;
    let screen_h = state.config.height as f32;
    let uniform = ScreenUniform {
        screen_size: [screen_w, screen_h],
        _pad: [0.0, 0.0],
    };
    state
        .queue
        .write_buffer(&state.screen_buffer, 0, bytemuck::bytes_of(&uniform));

    let mut vertices = std::mem::take(&mut state.vertices);
    let mut indices = std::mem::take(&mut state.indices);
    let mut fg_vertices = std::mem::take(&mut state.fg_vertices);
    let mut fg_indices = std::mem::take(&mut state.fg_indices);
    vertices.clear();
    indices.clear();
    fg_vertices.clear();
    fg_indices.clear();

    let mut gutter_fg_vertices = Vec::new();
    let mut gutter_fg_indices = Vec::new();

    let text_key = compute_frame_text_key(frame, screen_w, screen_h);
    let text_cache_hit = state.cached_text_key == text_key && state.cached_text_key != 0;

    let has_gutter = frame.gutter_width > 0.0;
    if has_gutter {
        push_quad(
            &mut vertices,
            &mut indices,
            0.0,
            0.0,
            frame.gutter_width,
            screen_h,
            [0.0, 0.0],
            [0.0, 0.0],
            frame.gutter_background.to_normalized_f32(),
            MODE_SOLID,
        );
    }

    let metrics = Metrics::new(frame.font_size, frame.line_height);
    let attrs = Attrs::new().family(Family::Monospace);
    let wrap_width = if frame.soft_wrap {
        Some((screen_w - frame.gutter_width - frame.font_size).max(frame.font_size * 4.0))
    } else {
        None
    };
    let text_origin_x = if has_gutter {
        frame.gutter_width + (frame.font_size * 0.5)
    } else {
        frame.font_size * 0.4
    } - if frame.soft_wrap { 0.0 } else { frame.scroll_x };

    let mut line_layouts: Vec<(usize, f32, usize)> = if text_cache_hit {
        std::mem::take(&mut state.cached_line_layouts)
    } else {
        Vec::with_capacity(frame.lines.len())
    };
    let mut byte_pos_maps: Vec<HashMap<usize, (f32, f32)>> = if text_cache_hit {
        std::mem::take(&mut state.cached_byte_pos_maps)
    } else {
        Vec::with_capacity(frame.lines.len())
    };
    let mut line_ends: Vec<(f32, f32)> = if text_cache_hit {
        std::mem::take(&mut state.cached_line_ends)
    } else {
        Vec::with_capacity(frame.lines.len())
    };

    if text_cache_hit {
        gutter_fg_vertices.extend_from_slice(&state.cached_gutter_vertices);
        gutter_fg_indices.extend_from_slice(&state.cached_gutter_indices);
        fg_vertices.extend_from_slice(&state.cached_fg_vertices);
        fg_indices.extend_from_slice(&state.cached_fg_indices);
    } else {
        let mut current_y = frame
            .content_y_offset
            .unwrap_or_else(|| (frame.first_visible_line as f32) * frame.line_height - frame.scroll_y);
        for line in &frame.lines {
            let doc_line_idx = line.line_number.saturating_sub(1);
            let row_count = if wrap_width.is_some() && !line.text.is_empty() {
                let buf = get_or_shape_line(
                    &mut state.shaped_cache,
                    font_system,
                    &line.text,
                    metrics,
                    attrs,
                    wrap_width,
                );
                buf.layout_runs().count().max(1)
            } else {
                1
            };
            let block_h = (row_count as f32) * frame.line_height;
            let y_top = current_y;
            current_y += block_h;
            line_layouts.push((doc_line_idx, y_top, row_count));

            if y_top + block_h < 0.0 || y_top > screen_h {
                byte_pos_maps.push(HashMap::new());
                line_ends.push((text_origin_x, y_top));
                continue;
            }

            if has_gutter {
                let num_str = line.line_number.to_string();
                let _ = draw_text_run(
                    state,
                    font_system,
                    swash_cache,
                    &mut gutter_fg_vertices,
                    &mut gutter_fg_indices,
                    &num_str,
                    metrics,
                    attrs,
                    &[],
                    frame.gutter_text,
                    frame.font_size * 0.4,
                    y_top,
                    None,
                );
                if let Some(fold) = frame.folds.iter().find(|f| f.line == doc_line_idx) {
                    let cx = (frame.gutter_width - frame.font_size * 0.44).max(frame.font_size * 0.28);
                    let cy = y_top + frame.line_height * 0.5;
                    let r = (frame.font_size * 0.30).max(5.5);
                    let color = frame.gutter_text.to_normalized_f32();
                    let (p0, p1, p2) = if fold.is_folded {
                        (
                            [cx - r * 0.45, cy - r * 0.75],
                            [cx + r * 0.65, cy],
                            [cx - r * 0.45, cy + r * 0.75],
                        )
                    } else {
                        (
                            [cx - r * 0.75, cy - r * 0.45],
                            [cx + r * 0.75, cy - r * 0.45],
                            [cx, cy + r * 0.65],
                        )
                    };
                    let base = gutter_fg_vertices.len() as u32;
                    gutter_fg_vertices.push(Vertex {
                        pos: p0,
                        uv: [0.0, 0.0],
                        color,
                        mode: MODE_SOLID,
                    });
                    gutter_fg_vertices.push(Vertex {
                        pos: p1,
                        uv: [0.0, 0.0],
                        color,
                        mode: MODE_SOLID,
                    });
                    gutter_fg_vertices.push(Vertex {
                        pos: p2,
                        uv: [0.0, 0.0],
                        color,
                        mode: MODE_SOLID,
                    });
                    gutter_fg_indices.extend_from_slice(&[base, base + 1, base + 2]);
                }
            }

            let (byte_pos_map, _) = draw_text_run(
                state,
                font_system,
                swash_cache,
                &mut fg_vertices,
                &mut fg_indices,
                &line.text,
                metrics,
                attrs,
                &line.spans,
                frame.default_text,
                text_origin_x,
                y_top,
                wrap_width,
            );
            let (line_end_x, line_end_y) = byte_pos_map
                .get(&line.text.len())
                .copied()
                .unwrap_or((text_origin_x, y_top));
            if frame.folds.iter().any(|f| f.line == doc_line_idx && f.is_folded) {
                let _ = draw_text_run(
                    state,
                    font_system,
                    swash_cache,
                    &mut fg_vertices,
                    &mut fg_indices,
                    " ...",
                    metrics,
                    attrs,
                    &[],
                    frame.gutter_text,
                    line_end_x,
                    line_end_y,
                    None,
                );
            }
            byte_pos_maps.push(byte_pos_map);
            line_ends.push((line_end_x, line_end_y));
        }

        state.cached_text_key = text_key;
        state.cached_gutter_vertices = gutter_fg_vertices.clone();
        state.cached_gutter_indices = gutter_fg_indices.clone();
        state.cached_fg_vertices = fg_vertices.clone();
        state.cached_fg_indices = fg_indices.clone();
    }

    let mut cursor_quad: Option<(f32, f32, f32, f32)> = None;
    let gutter_fg_base = vertices.len() as u32;
    vertices.extend_from_slice(&gutter_fg_vertices);
    indices.extend(gutter_fg_indices.iter().map(|i| i + gutter_fg_base));
    let gutter_index_end = indices.len() as u32;

    for (idx, (line, &(doc_line_idx, y_top, row_count))) in
        frame.lines.iter().zip(line_layouts.iter()).enumerate()
    {
        let block_h = (row_count as f32) * frame.line_height;
        if y_top + block_h < 0.0 || y_top > screen_h {
            continue;
        }

        if has_gutter && frame.cursor_line == Some(doc_line_idx) {
            push_quad(
                &mut vertices,
                &mut indices,
                frame.gutter_width,
                y_top,
                (screen_w - frame.gutter_width).max(0.0),
                block_h,
                [0.0, 0.0],
                [0.0, 0.0],
                frame.active_line_color.to_normalized_f32(),
                MODE_SOLID,
            );
        }

        let byte_pos_map = &byte_pos_maps[idx];
        let (line_end_x, line_end_y) = line_ends[idx];

        for &(b_line, b_col) in &frame.matching_brackets {
            if b_line == doc_line_idx {
                let (bx, by) = byte_pos_map
                    .get(&b_col.min(line.text.len()))
                    .copied()
                    .unwrap_or((text_origin_x, y_top));
                push_quad(
                    &mut vertices,
                    &mut indices,
                    bx,
                    by,
                    (frame.font_size * 0.62).max(6.0),
                    frame.line_height,
                    [0.0, 0.0],
                    [0.0, 0.0],
                    [0.35, 0.55, 0.85, 0.35],
                    MODE_SOLID,
                );
            }
        }

        for &(s_line, s_start, s_end) in &frame.search_highlights {
            if s_line == doc_line_idx && s_start < s_end {
                let (sx, sy) = byte_pos_map
                    .get(&s_start.min(line.text.len()))
                    .copied()
                    .unwrap_or((text_origin_x, y_top));
                let (ex, ey) = byte_pos_map
                    .get(&s_end.min(line.text.len()))
                    .copied()
                    .unwrap_or((line_end_x, line_end_y));
                let match_color = [0.95, 0.72, 0.15, 0.35];
                if (sy - ey).abs() < 1.0 {
                    let w = (ex - sx).max(4.0);
                    push_quad(
                        &mut vertices,
                        &mut indices,
                        sx,
                        sy,
                        w,
                        frame.line_height,
                        [0.0, 0.0],
                        [0.0, 0.0],
                        match_color,
                        MODE_SOLID,
                    );
                } else {
                    let right_edge =
                        (screen_w - frame.font_size * 0.2).max(sx + frame.font_size);
                    push_quad(
                        &mut vertices,
                        &mut indices,
                        sx,
                        sy,
                        (right_edge - sx).max(4.0),
                        frame.line_height,
                        [0.0, 0.0],
                        [0.0, 0.0],
                        match_color,
                        MODE_SOLID,
                    );
                    let w_end = (ex - text_origin_x).max(4.0);
                    push_quad(
                        &mut vertices,
                        &mut indices,
                        text_origin_x,
                        ey,
                        w_end,
                        frame.line_height,
                        [0.0, 0.0],
                        [0.0, 0.0],
                        match_color,
                        MODE_SOLID,
                    );
                }
            }
        }

        if let Some((sel_start_line, sel_start_col, sel_end_line, sel_end_col)) = frame.selection {
            if doc_line_idx >= sel_start_line && doc_line_idx <= sel_end_line {
                let (x_start, y_start) = if doc_line_idx == sel_start_line {
                    let (sx, sy) = byte_pos_map
                        .get(&sel_start_col.min(line.text.len()))
                        .copied()
                        .unwrap_or((line_end_x, line_end_y));
                    sel_coords.start_x = sx;
                    sel_coords.start_y = sy + frame.line_height;
                    sel_coords.active = true;
                    (sx, sy)
                } else {
                    (text_origin_x, y_top)
                };
                let (x_end, y_end) = if doc_line_idx == sel_end_line {
                    let (ex, ey) = byte_pos_map
                        .get(&sel_end_col.min(line.text.len()))
                        .copied()
                        .unwrap_or((line_end_x, line_end_y));
                    sel_coords.end_x = ex;
                    sel_coords.end_y = ey + frame.line_height;
                    (ex, ey)
                } else {
                    (
                        (line_end_x + frame.font_size * 0.5).max(text_origin_x + frame.font_size * 0.5),
                        line_end_y,
                    )
                };
                if (y_start - y_end).abs() < 1.0 {
                    let width = (x_end - x_start).max(if doc_line_idx < sel_end_line {
                        frame.font_size * 0.4
                    } else {
                        0.0
                    });
                    if width > 0.0 {
                        push_quad(
                            &mut vertices,
                            &mut indices,
                            x_start,
                            y_start,
                            width,
                            frame.line_height,
                            [0.0, 0.0],
                            [0.0, 0.0],
                            frame.selection_color.to_normalized_f32(),
                            MODE_SOLID,
                        );
                    }
                } else {
                    let right_edge = (screen_w - frame.font_size * 0.2).max(x_start + frame.font_size);
                    push_quad(
                        &mut vertices,
                        &mut indices,
                        x_start,
                        y_start,
                        (right_edge - x_start).max(frame.font_size * 0.4),
                        frame.line_height,
                        [0.0, 0.0],
                        [0.0, 0.0],
                        frame.selection_color.to_normalized_f32(),
                        MODE_SOLID,
                    );
                    let mut mid_y = y_start + frame.line_height;
                    while mid_y + 1.0 < y_end {
                        push_quad(
                            &mut vertices,
                            &mut indices,
                            text_origin_x,
                            mid_y,
                            (right_edge - text_origin_x).max(frame.font_size * 0.4),
                            frame.line_height,
                            [0.0, 0.0],
                            [0.0, 0.0],
                            frame.selection_color.to_normalized_f32(),
                            MODE_SOLID,
                        );
                        mid_y += frame.line_height;
                    }
                    let end_w = (x_end - text_origin_x).max(0.0);
                    if end_w > 0.0 {
                        push_quad(
                            &mut vertices,
                            &mut indices,
                            text_origin_x,
                            y_end,
                            end_w,
                            frame.line_height,
                            [0.0, 0.0],
                            [0.0, 0.0],
                            frame.selection_color.to_normalized_f32(),
                            MODE_SOLID,
                        );
                    }
                }
            }
        }

        // Indent guides
        if has_gutter && frame.show_indent_guides && frame.indent_width > 0 {
            let leading_spaces = line.text.bytes().take_while(|&b| b == b' ').count();
            let space_w = frame.font_size * 0.6;
            let mut indent_col = frame.indent_width;
            while indent_col <= leading_spaces {
                let gx = text_origin_x + (indent_col as f32) * space_w;
                push_quad(
                    &mut vertices,
                    &mut indices,
                    gx,
                    y_top,
                    1.0,
                    frame.line_height,
                    [0.0, 0.0],
                    [0.0, 0.0],
                    [0.35, 0.39, 0.46, 0.35],
                    MODE_SOLID,
                );
                indent_col += frame.indent_width;
            }
        }

        // Diagnostic underlines
        for diag in frame.diagnostics.iter().filter(|d| d.line == doc_line_idx) {
            let (sx, sy) = byte_pos_map
                .get(&diag.start_col_byte.min(line.text.len()))
                .copied()
                .unwrap_or((text_origin_x, y_top));
            let (ex, ey) = byte_pos_map
                .get(&diag.end_col_byte.min(line.text.len()))
                .copied()
                .unwrap_or((sx + frame.font_size * 0.6, sy));
            let end_x = if (ey - sy).abs() < 1.0 { ex } else { sx + frame.font_size * 0.6 };
            let color = if diag.is_error {
                [0.90, 0.32, 0.35, 1.0]
            } else {
                [0.90, 0.72, 0.30, 1.0]
            };
            push_quad(
                &mut vertices,
                &mut indices,
                sx,
                sy + frame.line_height - 3.0,
                (end_x - sx).max(frame.font_size * 0.5),
                2.5,
                [0.0, 0.0],
                [0.0, 0.0],
                color,
                MODE_SOLID,
            );
        }

        if frame.cursor_line == Some(doc_line_idx) {
            let (caret_x, caret_y) = if frame.cursor_byte_in_line == 0 {
                (text_origin_x, y_top)
            } else {
                byte_pos_map
                    .get(&frame.cursor_byte_in_line.min(line.text.len()))
                    .copied()
                    .unwrap_or((line_end_x, line_end_y))
            };
            sel_coords.caret_x = caret_x;
            sel_coords.caret_y = caret_y;
            sel_coords.caret_h = frame.line_height;
            sel_coords.caret_valid = true;
            if cursor_visible {
                cursor_quad = Some((
                    caret_x,
                    caret_y + (frame.line_height * 0.1),
                    (frame.font_size * 0.08).max(2.0),
                    frame.line_height * 0.8,
                ));
            }
        }
    }

    // Vertical scrollbar thumb
    let total_content_h = (frame.total_lines as f32) * frame.line_height;
    if total_content_h > screen_h && screen_h > 0.0 {
        let thumb_h = ((screen_h / total_content_h) * screen_h).max(24.0);
        let max_scroll = (total_content_h - screen_h).max(1.0);
        let thumb_y = (frame.scroll_y / max_scroll) * (screen_h - thumb_h);
        push_quad(
            &mut vertices,
            &mut indices,
            (screen_w - 8.0).max(0.0),
            thumb_y,
            6.0,
            thumb_h,
            [0.0, 0.0],
            [0.0, 0.0],
            [0.55, 0.60, 0.68, 0.45],
            MODE_SOLID,
        );
    }

    let fg_base = vertices.len() as u32;
    vertices.extend_from_slice(&fg_vertices);
    indices.extend(fg_indices.iter().map(|i| i + fg_base));

    if let Some((cx, cy, cw, ch)) = cursor_quad {
        push_quad(
            &mut vertices,
            &mut indices,
            cx,
            cy,
            cw,
            ch,
            [0.0, 0.0],
            [0.0, 0.0],
            frame.cursor_color.to_normalized_f32(),
            MODE_SOLID,
        );
    }

    let view = output
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = state
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("devsuite-encoder"),
        });

    let bg = frame.background.to_normalized_f32();
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("devsuite-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(bg[0]),
                        g: f64::from(bg[1]),
                        b: f64::from(bg[2]),
                        a: f64::from(bg[3]),
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if !indices.is_empty() {
            let vbuf = state
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("quad-vbuf"),
                    contents: bytemuck::cast_slice(&vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            let ibuf = state
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("quad-ibuf"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                });

            pass.set_pipeline(&state.pipeline);
            pass.set_bind_group(0, &state.screen_bind_group, &[]);
            pass.set_bind_group(1, &state.atlas_bind_group, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
            if gutter_index_end > 0 {
                pass.set_scissor_rect(0, 0, state.config.width, state.config.height);
                pass.draw_indexed(0..gutter_index_end, 0, 0..1);
            }
            let total_indices = indices.len() as u32;
            if total_indices > gutter_index_end {
                let clip_x = if has_gutter {
                    (frame.gutter_width.ceil() as u32).min(state.config.width)
                } else {
                    0
                };
                let clip_w = state.config.width.saturating_sub(clip_x);
                if clip_w > 0 {
                    pass.set_scissor_rect(clip_x, 0, clip_w, state.config.height);
                    pass.draw_indexed(gutter_index_end..total_indices, 0, 0..1);
                }
            }
        }
    }

    state.queue.submit(Some(encoder.finish()));
    output.present();
    let end_y = line_layouts
        .last()
        .map(|&(_, y_top, rows)| y_top + (rows as f32) * frame.line_height)
        .unwrap_or(0.0);
    let total_content_height = if frame.first_visible_line == 0 {
        (end_y + frame.scroll_y).max(frame.line_height)
    } else {
        (frame.total_lines as f32) * frame.line_height
    };
    let snapshot = HitTestSnapshot {
        lines: frame
            .lines
            .iter()
            .zip(line_layouts.iter())
            .filter(|&(_, &(_, y_top, row_count))| {
                let block_h = (row_count as f32) * frame.line_height;
                y_top + block_h >= -frame.line_height && y_top <= screen_h + frame.line_height
            })
            .map(|(line, &(doc_line, y_top, row_count))| HitTestLine {
                doc_line,
                y_top,
                row_count,
                text: line.text.clone(),
            })
            .collect(),
        text_origin_x,
        font_size: frame.font_size,
        line_height: frame.line_height,
        wrap_width,
        total_content_height,
    };

    state.vertices = vertices;
    state.indices = indices;
    state.fg_vertices = fg_vertices;
    state.fg_indices = fg_indices;
    state.cached_line_layouts = line_layouts;
    state.cached_byte_pos_maps = byte_pos_maps;
    state.cached_line_ends = line_ends;
    (sel_coords, Some(snapshot))
}

thread_local! {
    static HIT_TEST_FONT_SYSTEM: RefCell<FontSystem> = RefCell::new(create_font_system());
    static HIT_TEST_LOADED_FONTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn measure_wrapped_row_count(
    text: &str,
    font_size: f32,
    line_height: f32,
    wrap_width: f32,
) -> usize {
    if text.is_empty() || wrap_width <= 0.0 {
        return 1;
    }
    // Fast path: if conservative monospace upper bound fits on 1 line, skip shaping.
    let approx_chars_per_line = (wrap_width / (font_size * 0.65)).floor().max(1.0) as usize;
    if text.len() <= approx_chars_per_line {
        return 1;
    }
    HIT_TEST_FONT_SYSTEM.with(|fs_cell| {
        let mut font_system = fs_cell.borrow_mut();
        let metrics = Metrics::new(font_size.max(8.0), line_height.max(10.0));
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_size(&mut font_system, Some(wrap_width), None);
        buffer.set_text(
            &mut font_system,
            text,
            Attrs::new().family(Family::Monospace),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut font_system, false);
        buffer.layout_runs().count().max(1)
    })
}

pub fn hit_test_wrapped_line_byte_col(
    text: &str,
    font_size: f32,
    line_height: f32,
    wrap_width: Option<f32>,
    target_row: usize,
    rel_x: f32,
) -> usize {
    if text.is_empty() {
        return 0;
    }
    HIT_TEST_FONT_SYSTEM.with(|fs_cell| {
        let mut font_system = fs_cell.borrow_mut();
        let metrics = Metrics::new(font_size.max(8.0), line_height.max(10.0));
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_size(&mut font_system, wrap_width, None);
        buffer.set_text(
            &mut font_system,
            text,
            Attrs::new().family(Family::Monospace),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut font_system, false);

        if let Some(run) = buffer.layout_runs().nth(target_row) {
            if rel_x <= 0.0 {
                return run.glyphs.first().map_or(0, |g| g.start);
            }
            for glyph in run.glyphs {
                let mid = glyph.x + glyph.w * 0.5;
                if rel_x < mid {
                    return glyph.start;
                }
            }
            return run.glyphs.last().map_or(text.len(), |g| g.end);
        }
        if target_row == 0 && rel_x <= 0.0 {
            0
        } else {
            text.len()
        }
    })
}

pub fn hit_test_line_byte_col(
    text: &str,
    font_size: f32,
    line_height: f32,
    rel_x: f32,
) -> usize {
    if text.is_empty() || rel_x <= 0.0 {
        return 0;
    }
    HIT_TEST_FONT_SYSTEM.with(|fs_cell| {
        let mut font_system = fs_cell.borrow_mut();
        let metrics = Metrics::new(font_size.max(8.0), line_height.max(10.0));
        let mut buffer = Buffer::new(&mut font_system, metrics);
        buffer.set_size(&mut font_system, None, None);
        buffer.set_text(
            &mut font_system,
            text,
            Attrs::new().family(Family::Monospace),
            Shaping::Advanced,
        );
        buffer.shape_until_scroll(&mut font_system, false);

        if let Some(run) = buffer.layout_runs().next() {
            for glyph in run.glyphs {
                let mid = glyph.x + glyph.w * 0.5;
                if rel_x < mid {
                    return glyph.start;
                }
            }
            return text.len();
        }
        let approx = ((rel_x / (font_size * 0.6)).round() as usize).min(text.len());
        let mut clamped = approx;
        while clamped > 0 && !text.is_char_boundary(clamped) {
            clamped -= 1;
        }
        clamped
    })
}

fn get_or_shape_line<'a>(
    cache: &'a mut HashMap<ShapedLineKey, Buffer>,
    font_system: &mut FontSystem,
    text: &str,
    metrics: Metrics,
    attrs: Attrs<'_>,
    wrap_width: Option<f32>,
) -> &'a Buffer {
    let key = ShapedLineKey {
        text: text.to_owned(),
        font_size_bits: metrics.font_size.to_bits(),
        line_height_bits: metrics.line_height.to_bits(),
        wrap_width_bits: wrap_width.unwrap_or(0.0).to_bits(),
    };
    if !cache.contains_key(&key) {
        if cache.len() >= MAX_SHAPED_CACHE {
            cache.clear();
        }
        let mut buffer = Buffer::new(font_system, metrics);
        if let Some(w) = wrap_width {
            buffer.set_wrap(font_system, Wrap::WordOrGlyph);
            buffer.set_size(font_system, Some(w), None);
        } else {
            buffer.set_wrap(font_system, Wrap::None);
            buffer.set_size(font_system, None, None);
        }
        buffer.set_text(font_system, text, attrs, Shaping::Advanced);
        buffer.shape_until_scroll(font_system, false);
        cache.insert(key.clone(), buffer);
    }
    cache.get(&key).expect("just inserted")
}

#[allow(clippy::too_many_arguments)]
fn draw_text_run(
    state: &mut GpuSurfaceState,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u32>,
    text: &str,
    metrics: Metrics,
    attrs: Attrs<'_>,
    spans: &[shared_abi::StyledSpan],
    default_color: RgbaColor,
    origin_x: f32,
    origin_y: f32,
    wrap_width: Option<f32>,
) -> (HashMap<usize, (f32, f32)>, usize) {
    let mut byte_pos_map = HashMap::new();
    byte_pos_map.insert(0, (origin_x, origin_y));
    if text.is_empty() {
        return (byte_pos_map, 1);
    }

    let mut row_count = 0usize;
    let runs_data: Vec<(f32, usize, Vec<(usize, usize, f32, f32, f32, f32, CacheKey)>)> = {
        let buffer = get_or_shape_line(
            &mut state.shaped_cache,
            font_system,
            text,
            metrics,
            attrs,
            wrap_width,
        );
        buffer
            .layout_runs()
            .enumerate()
            .map(|(row_idx, run)| {
                let row_y = origin_y + (row_idx as f32) * metrics.line_height;
                let glyphs = run
                    .glyphs
                    .iter()
                    .map(|g| {
                        let physical = g.physical((origin_x, origin_y + run.line_y), 1.0);
                        (
                            g.start,
                            g.end,
                            g.x,
                            g.w,
                            physical.x as f32,
                            physical.y as f32,
                            physical.cache_key,
                        )
                    })
                    .collect();
                (row_y, row_idx, glyphs)
            })
            .collect()
    };

    for (row_y, _row_idx, glyphs) in runs_data {
        row_count += 1;
        for (start, end, gx, gw, px, py, cache_key) in glyphs {
            let color = span_color_for_byte(spans, start, default_color);
            let x_pos = origin_x + gx;
            byte_pos_map.entry(start).or_insert((x_pos, row_y));
            byte_pos_map.insert(end, (x_pos + gw, row_y));

            if let Some(entry) = ensure_glyph(state, font_system, swash_cache, cache_key) {
                let mode = if entry.is_color {
                    MODE_GLYPH_COLOR
                } else {
                    MODE_GLYPH_MASK
                };
                push_quad(
                    vertices,
                    indices,
                    px + entry.offset[0],
                    py - entry.offset[1],
                    entry.size[0],
                    entry.size[1],
                    entry.uv_min,
                    entry.uv_max,
                    color.to_normalized_f32(),
                    mode,
                );
            }
        }
    }

    (byte_pos_map, row_count.max(1))
}

fn span_color_for_byte(
    spans: &[shared_abi::StyledSpan],
    byte_offset: usize,
    default_color: RgbaColor,
) -> RgbaColor {
    spans
        .iter()
        .find(|s| byte_offset >= s.start_byte && byte_offset < s.end_byte)
        .map_or(default_color, |s| s.color)
}

fn ensure_glyph(
    state: &mut GpuSurfaceState,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    key: CacheKey,
) -> Option<CachedGlyph> {
    if let Some(&entry) = state.atlas.entries.get(&key) {
        return Some(entry);
    }

    let image = swash_cache.get_image_uncached(font_system, key)?;
    let w = image.placement.width;
    let h = image.placement.height;
    if w == 0 || h == 0 {
        return None;
    }

    let (ax, ay) = match state.atlas.allocate(w, h) {
        Some(pos) => pos,
        None => {
            state.atlas.clear();
            state.cached_text_key = 0;
            state.atlas.allocate(w, h)?
        }
    };

    let (rgba, is_color) = match image.content {
        SwashContent::Mask => {
            let mut buf = Vec::with_capacity((w * h * 4) as usize);
            for alpha in image.data {
                buf.extend_from_slice(&[255, 255, 255, alpha]);
            }
            (buf, false)
        }
        SwashContent::Color => (image.data, true),
        SwashContent::SubpixelMask => {
            let mut buf = Vec::with_capacity((w * h * 4) as usize);
            for chunk in image.data.chunks_exact(3) {
                let alpha = chunk[0].max(chunk[1]).max(chunk[2]);
                buf.extend_from_slice(&[chunk[0], chunk[1], chunk[2], alpha]);
            }
            (buf, false)
        }
    };

    state.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &state.atlas_texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: ax, y: ay, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );

    let entry = CachedGlyph {
        uv_min: [ax as f32 / ATLAS_SIZE as f32, ay as f32 / ATLAS_SIZE as f32],
        uv_max: [
            (ax + w) as f32 / ATLAS_SIZE as f32,
            (ay + h) as f32 / ATLAS_SIZE as f32,
        ],
        size: [w as f32, h as f32],
        offset: [image.placement.left as f32, image.placement.top as f32],
        is_color,
    };
    state.atlas.entries.insert(key, entry);
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::{RenderEngine, ShelfAtlas};
    use shared_abi::RenderFrame;

    #[test]
    fn shelf_atlas_packs_glyphs_and_clears_when_full() {
        let mut atlas = ShelfAtlas::new(32, 32);
        let a = atlas.allocate(10, 10).unwrap();
        let b = atlas.allocate(10, 12).unwrap();
        let c = atlas.allocate(10, 10).unwrap();
        assert_eq!(a, (1, 1));
        assert_eq!(b, (12, 1));
        assert_eq!(c, (1, 14));
        assert!(atlas.allocate(20, 20).is_none());

        atlas.clear();
        assert_eq!(atlas.allocate(20, 20), Some((1, 1)));
    }

    #[test]
    fn render_engine_accepts_frames_and_detaches_cleanly() {
        let engine = RenderEngine::new();
        engine.resize(1080, 1920);
        engine.submit_frame(RenderFrame::default());
        engine.detach_surface_sync();
    }
}
