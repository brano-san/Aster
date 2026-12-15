use aster_gfx::atlas::Slot;
use aster_gfx::render::{DrawList, Instance};
use aster_platform::{PlatformError, RenderError};
use glow::HasContext;
use glutin::api::egl::config::Config;
use glutin::api::egl::context::PossiblyCurrentContext;
use glutin::api::egl::device::Device;
use glutin::api::egl::display::Display;
use glutin::api::egl::surface::Surface;
use glutin::config::{Api, ColorBufferType, ConfigSurfaceTypes, ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, Robustness, Version};
use glutin::error::ErrorKind;
use glutin::platform::x11::X11GlConfigExt;
use glutin::prelude::*;
use glutin::surface::{SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use winit::raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use std::cell::RefCell;
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::sync::{Arc, OnceLock};
use std::thread::ThreadId;

mod shader {
    include!(concat!(env!("OUT_DIR"), "/ui_glsl.rs"));
}

#[repr(C)]
struct Globals {
    viewport: [f32; 2],
    text_contrast: f32,
    pad: f32,
}

type ResetStatus = unsafe extern "system" fn() -> u32;

struct Shared {
    gl: glow::Context,
    context: PossiblyCurrentContext,
    display: Display,
    config: Config,
    program: glow::Program,
    reset_status: Option<ResetStatus>,
    render_thread: OnceLock<ThreadId>,
}

pub struct GlDevice {
    shared: Arc<Shared>,
    pub software: bool,
}

unsafe impl Send for GlDevice {}

fn err(e: impl std::fmt::Display) -> PlatformError {
    PlatformError::new(-1, e.to_string())
}

fn classify(e: glutin::error::Error) -> RenderError {
    if e.error_kind() == ErrorKind::ContextLost {
        RenderError::DeviceLost
    } else {
        RenderError::Other(err(e))
    }
}

fn size(v: u32) -> NonZeroU32 {
    NonZeroU32::new(v.max(1)).unwrap()
}

unsafe fn program(gl: &glow::Context) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    let mut shaders = Vec::new();
    for (kind, src) in [(glow::VERTEX_SHADER, shader::VERTEX), (glow::FRAGMENT_SHADER, shader::FRAGMENT)] {
        let s = gl.create_shader(kind)?;
        gl.shader_source(s, src);
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(gl.get_shader_info_log(s));
        }
        gl.attach_shader(program, s);
        shaders.push(s);
    }
    gl.link_program(program);
    for s in shaders {
        gl.detach_shader(program, s);
        gl.delete_shader(s);
    }
    if !gl.get_program_link_status(program) {
        return Err(gl.get_program_info_log(program));
    }
    gl.use_program(Some(program));
    for name in shader::UNIFORM_BLOCKS {
        let index = gl.get_uniform_block_index(program, name).ok_or_else(|| format!("uniform block {name}"))?;
        gl.uniform_block_binding(program, index, 0);
    }
    for &(name, unit) in shader::SAMPLERS {
        gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit as i32);
    }
    Ok(program)
}

fn rgba_len(w: u32, h: u32) -> Option<usize> {
    let len = w.checked_mul(h)?.checked_mul(4)?;
    (len > 0 && len <= i32::MAX as u32).then_some(len as usize)
}

fn upload_bytes(side: u32, slot: Slot, bytes: &[u8]) -> Option<&[u8]> {
    if slot.x.checked_add(slot.w)? > side || slot.y.checked_add(slot.h)? > side { return None; }
    bytes.get(..rgba_len(slot.w, slot.h)?)
}

unsafe fn framebuffer(gl: &glow::Context, w: u32, h: u32) -> Result<(glow::Framebuffer, glow::Texture), PlatformError> {
    let limit = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(0) as u32;
    if w > limit || h > limit || rgba_len(w, h).is_none() {
        return Err(err(format!("invalid texture size {w}x{h}, device limit {limit}")));
    }
    let tex = gl.create_texture().map_err(err)?;
    let result = (|| {
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, w as i32, h as i32);
        let status = gl.get_error();
        if status != glow::NO_ERROR { return Err(err(format!("texture allocation: {status:#x}"))); }
        let fbo = gl.create_framebuffer().map_err(err)?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fbo);
            return Err(err(format!("incomplete framebuffer: {status:#x}")));
        }
        Ok((fbo, tex))
    })();
    if result.is_err() { gl.delete_texture(tex); }
    result
}

unsafe fn cleared_texture(gl: &glow::Context, side: u32) -> Result<glow::Texture, PlatformError> {
    let (fbo, tex) = framebuffer(gl, side, side)?;
    gl.clear_color(0.0, 0.0, 0.0, 0.0);
    gl.clear(glow::COLOR_BUFFER_BIT);
    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    gl.delete_framebuffer(fbo);
    Ok(tex)
}

unsafe fn update(gl: &glow::Context, tex: glow::Texture, slot: Slot, rgba: &[u8]) {
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_sub_image_2d(
        glow::TEXTURE_2D,
        0,
        slot.x as i32,
        slot.y as i32,
        slot.w as i32,
        slot.h as i32,
        glow::RGBA,
        glow::UNSIGNED_BYTE,
        glow::PixelUnpackData::Slice(Some(rgba)),
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    alpha: u8,
    transparent: bool,
    rgb8: bool,
    samples: u8,
    depth: u8,
    stencil: u8,
}

fn pick(candidates: &[Candidate]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.rgb8 && c.samples <= 1)
        .min_by_key(|(_, c)| (c.depth, c.stencil, !(c.alpha == 8 && c.transparent), c.alpha))
        .map(|(i, _)| i)
}

fn transparent(config: &Config) -> bool {
    config.alpha_size() == 8 && config.supports_transparency() == Some(true)
}

fn choose(display: &Display, surfaces: ConfigSurfaceTypes) -> Result<Config, PlatformError> {
    let template = ConfigTemplateBuilder::new()
        .with_alpha_size(0)
        .with_depth_size(0)
        .with_stencil_size(0)
        .with_api(Api::GLES3)
        .with_surface_type(surfaces)
        .build();
    let rgb8 = Some(ColorBufferType::Rgb { r_size: 8, g_size: 8, b_size: 8 });
    let mut configs: Vec<Config> = unsafe { display.find_configs(template) }.map_err(err)?.collect();
    let candidates: Vec<Candidate> = configs
        .iter()
        .map(|c| Candidate {
            alpha: c.alpha_size(),
            transparent: transparent(c),
            rgb8: c.color_buffer_type() == rgb8,
            samples: c.num_samples(),
            depth: c.depth_size(),
            stencil: c.stencil_size(),
        })
        .collect();
    let i = pick(&candidates).ok_or_else(|| PlatformError::new(-1, "no 8-bit OpenGL ES 3 config"))?;
    Ok(configs.swap_remove(i))
}

thread_local! {
    static WINDOW_CONFIG: RefCell<Option<(Display, Config)>> = const { RefCell::new(None) };
}

fn window_config(raw: RawDisplayHandle) -> Result<(Display, Config), PlatformError> {
    WINDOW_CONFIG.with_borrow_mut(|slot| {
        if let Some(found) = slot {
            return Ok(found.clone());
        }
        let display = unsafe { Display::new(raw) }.map_err(err)?;
        let config = choose(&display, ConfigSurfaceTypes::WINDOW)?;
        *slot = Some((display.clone(), config.clone()));
        Ok((display, config))
    })
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WindowVisual {
    pub transparent: bool,
    pub x11_visual: Option<u32>,
}

pub(crate) fn window_visual(raw: RawDisplayHandle) -> Option<WindowVisual> {
    let (_, config) = window_config(raw).map_err(|e| tracing::warn!("window config: {e}")).ok()?;
    Some(WindowVisual { transparent: transparent(&config), x11_visual: config.x11_visual().map(|v| v.visual_id() as u32) })
}

impl GlDevice {
    pub(super) fn new(display: RawDisplayHandle) -> Result<Self, PlatformError> {
        let (display, config) = window_config(display)?;
        Self::with_config(display, config)
    }

    pub fn headless() -> Result<Self, PlatformError> {
        let devices: Vec<Device> = Device::query_devices().map_err(err)?.collect();
        let device = devices
            .iter()
            .find(|d| d.extensions().contains("EGL_MESA_device_software"))
            .or(devices.first())
            .ok_or_else(|| PlatformError::new(-1, "no EGL device"))?;
        let display = unsafe { Display::with_device(device, None) }.map_err(err)?;
        let config = choose(&display, ConfigSurfaceTypes::empty())?;
        Self::with_config(display, config)
    }

    pub fn config(&self) -> &Config {
        &self.shared.config
    }

    fn with_config(display: Display, config: Config) -> Result<Self, PlatformError> {
        let _span = tracing::info_span!("gl_device", transparent = transparent(&config)).entered();
        let attrs = |robustness| {
            ContextAttributesBuilder::new()
                .with_context_api(ContextApi::Gles(Some(Version::new(3, 0))))
                .with_robustness(robustness)
                .build(None)
        };
        let (context, robust) = match unsafe { display.create_context(&config, &attrs(Robustness::RobustLoseContextOnReset)) } {
            Ok(c) => (c, true),
            Err(_) => (unsafe { display.create_context(&config, &attrs(Robustness::NotRobust)) }.map_err(err)?, false),
        };
        let context = context.make_current_surfaceless().map_err(err)?;
        unsafe {
            let gl = glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s));
            let renderer = gl.get_parameter_string(glow::RENDERER);
            let software = ["llvmpipe", "softpipe", "SwiftShader"].iter().any(|s| renderer.contains(s));
            let reset_status = (robust
                && ["GL_KHR_robustness", "GL_EXT_robustness"].iter().any(|e| gl.supported_extensions().contains(*e)))
            .then(|| {
                [c"glGetGraphicsResetStatusKHR", c"glGetGraphicsResetStatusEXT", c"glGetGraphicsResetStatus"]
                    .into_iter()
                    .map(|name: &CStr| display.get_proc_address(name))
                    .find(|p| !p.is_null())
                    .map(|p| std::mem::transmute::<*const std::ffi::c_void, ResetStatus>(p))
            })
            .flatten();
            let unbind = |_: &String| { let _ = context.make_not_current_in_place(); };
            let program = program(&gl).inspect_err(unbind).map_err(|e| PlatformError::new(-1, format!("ui shader: {e}")))?;
            let sampler = gl.create_sampler().inspect_err(unbind).map_err(err)?;
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.sampler_parameter_i32(sampler, name, value as i32);
            }
            gl.bind_sampler(0, Some(sampler));
            gl.disable(glow::DITHER);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            context.make_not_current_in_place().map_err(err)?;
            tracing::info!(renderer, robust, "gl device ready");
            let shared = Shared {
                gl,
                context,
                display,
                config,
                program,
                reset_status,
                render_thread: OnceLock::new(),
            };
            #[expect(clippy::arc_with_non_send_sync)]
            let shared = Arc::new(shared);
            Ok(Self { shared, software })
        }
    }

    fn bind_to_current_thread(&self) -> Result<(), PlatformError> {
        let me = std::thread::current().id();
        let owner = *self.shared.render_thread.get_or_init(|| me);
        if owner != me {
            return Err(PlatformError::new(-1, "the graphics device already renders on another thread"));
        }
        Ok(())
    }
}

impl Shared {
    fn has_context(&self) -> bool {
        self.context.is_current() || self.context.make_current_surfaceless().is_ok()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if self.context.is_current() {
            let _ = self.context.make_not_current_in_place();
        }
    }
}

enum Target {
    Window(Surface<WindowSurface>),
    Offscreen(glow::Framebuffer, glow::Texture),
}

pub struct GlRenderer {
    frames: aster_gfx::damage::Frames,
    shared: Arc<Shared>,
    target: Target,
    vao: glow::VertexArray,
    instances: glow::Buffer,
    globals: glow::Buffer,
    atlas: glow::Texture,
    atlas_size: u32,
    lost: bool,
    size: (u32, u32),
}

impl GlRenderer {
    pub(super) fn new(dev: &GlDevice, window: RawWindowHandle, (w, h): (u32, u32), atlas_size: u32) -> Result<Self, PlatformError> {
        let _span = tracing::info_span!("renderer_new", software = dev.software).entered();
        dev.bind_to_current_thread()?;
        let s = &dev.shared;
        let attrs = SurfaceAttributesBuilder::<WindowSurface>::new().with_srgb(Some(false)).build(window, size(w), size(h));
        let surface = unsafe { s.display.create_window_surface(&s.config, &attrs) }.map_err(err)?;
        s.context.make_current(&surface).map_err(err)?;
        Self::with_target(dev, Target::Window(surface), (w, h), atlas_size)
    }

    pub fn offscreen(dev: &GlDevice, (w, h): (u32, u32), atlas_size: u32) -> Result<Self, PlatformError> {
        dev.bind_to_current_thread()?;
        let s = &dev.shared;
        s.context.make_current_surfaceless().map_err(err)?;
        unsafe {
            let (fbo, tex) = framebuffer(&s.gl, w.max(1), h.max(1)).inspect_err(|_| {
                let _ = s.context.make_not_current_in_place();
            })?;
            Self::with_target(dev, Target::Offscreen(fbo, tex), (w, h), atlas_size)
        }
    }

    fn with_target(dev: &GlDevice, target: Target, (w, h): (u32, u32), atlas_size: u32) -> Result<Self, PlatformError> {
        let gl = &dev.shared.gl;
        unsafe {
            let mut buffers = Vec::with_capacity(2);
            let mut array = None;
            let allocate = (|| {
                for _ in 0..2 { buffers.push(gl.create_buffer().map_err(err)?); }
                let vao = gl.create_vertex_array().map_err(err)?;
                array = Some(vao);
                Ok((vao, cleared_texture(gl, atlas_size)?))
            })();
            let (vao, atlas) = match allocate {
                Ok(pair) => pair,
                Err(error) => {
                    for buffer in buffers { gl.delete_buffer(buffer); }
                    if let Some(vao) = array { gl.delete_vertex_array(vao); }
                    if let Target::Offscreen(fbo, tex) = target {
                        gl.delete_framebuffer(fbo);
                        gl.delete_texture(tex);
                    }
                    let _ = dev.shared.context.make_not_current_in_place();
                    return Err(error);
                }
            };
            let (instances, globals) = (buffers[0], buffers[1]);
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(instances));
            let stride = size_of::<Instance>() as i32;
            for (loc, n, ty, offset) in [
                (0, 4, glow::FLOAT, 0),
                (1, 4, glow::FLOAT, 16),
                (2, 4, glow::FLOAT, 32),
                (3, 4, glow::UNSIGNED_BYTE, 48),
                (4, 2, glow::FLOAT, 52),
            ] {
                gl.vertex_attrib_pointer_f32(loc, n, ty, ty == glow::UNSIGNED_BYTE, stride, offset);
            }
            gl.vertex_attrib_pointer_i32(5, 1, glow::UNSIGNED_INT, stride, 60);
            for loc in 0..6 {
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_divisor(loc, 1);
            }
            gl.bind_vertex_array(None);
            tracing::info!(software = dev.software, "renderer ready");
            Ok(Self {
                frames: Default::default(),
                shared: dev.shared.clone(),
                target,
                vao,
                instances,
                globals,
                atlas,
                atlas_size,
                lost: false,
                size: (w.max(1), h.max(1)),
            })
        }
    }

    fn make_current(&self) -> Result<(), RenderError> {
        let s = &self.shared;
        match &self.target {
            Target::Window(surface) => s.context.make_current(surface),
            Target::Offscreen(..) => s.context.make_current_surfaceless(),
        }
        .map_err(classify)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == self.size {
            return;
        }
        if width > i32::MAX as u32 || height > i32::MAX as u32 { return; }
        let s = &self.shared;
        match &mut self.target {
            Target::Window(surface) => surface.resize(&s.context, size(width), size(height)),
            Target::Offscreen(fbo, tex) => unsafe {
                if !s.has_context() { self.lost = true; return; }
                let (next_fbo, next_tex) = match framebuffer(&s.gl, width, height) {
                    Ok(pair) => pair,
                    Err(e) => return tracing::warn!("offscreen texture: {e}"),
                };
                s.gl.delete_framebuffer(std::mem::replace(fbo, next_fbo));
                s.gl.delete_texture(std::mem::replace(tex, next_tex));
            },
        }
        self.frames = Default::default();
        self.size = (width, height);
    }

    pub fn read_pixels(&self) -> Vec<u8> {
        let (w, h) = self.size;
        let Some(len) = rgba_len(w, h) else { return Vec::new() };
        let mut out = Vec::new();
        if self.make_current().is_err() || out.try_reserve_exact(len).is_err() { return out; }
        out.resize(len, 0);
        unsafe {
            let fbo = match self.target { Target::Offscreen(fbo, _) => Some(fbo), Target::Window(_) => None };
            let gl = &self.shared.gl;
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut out)));
            if gl.get_error() != glow::NO_ERROR { out.clear(); }
        }
        out
    }

    pub fn set_swap_interval(&self, interval: u32) -> Result<(), RenderError> {
        let Target::Window(surface) = &self.target else { return Ok(()) };
        self.make_current()?;
        let interval = NonZeroU32::new(interval).map_or(SwapInterval::DontWait, SwapInterval::Wait);
        surface.set_swap_interval(&self.shared.context, interval).map_err(classify)
    }

    pub fn upload(&mut self, slot: Slot, rgba: &[u8]) {
        let Some(rgba) = upload_bytes(self.atlas_size, slot, rgba) else { return };
        if !self.shared.has_context() { self.lost = true; return; }
        unsafe { update(&self.shared.gl, self.atlas, slot, rgba) };
    }

    pub fn render(&mut self, list: &DrawList) -> Result<(), RenderError> {
        self.render_with(list, false, || {})
    }

    pub(crate) fn render_with(&mut self, list: &DrawList, exposed: bool, before_swap: impl FnOnce()) -> Result<(), RenderError> {
        let _span = tracing::trace_span!("render", n = list.instances.len()).entered();
        let force = exposed || matches!(self.target, Target::Offscreen(..)) || crate::capture::current().is_some();
        let mut frames = std::mem::take(&mut self.frames);
        let result = aster_platform::presentation::submit(&mut frames, list, self.size, force, |dirty| {
            self.draw(list, dirty, before_swap).map(|()| true)
        });
        self.frames = frames;
        result
    }

    fn draw(&mut self, list: &DrawList, changes: &[aster_gfx::damage::Bounds], before_swap: impl FnOnce()) -> Result<(), RenderError> {
        if self.lost { return Err(RenderError::DeviceLost); }
        self.make_current()?;
        let s = &*self.shared;
        let gl = &s.gl;
        let (w, h) = self.size;
        unsafe {
            let fbo = match &self.target {
                Target::Window(_) => None,
                Target::Offscreen(fbo, _) => Some(*fbo),
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.viewport(0, 0, w as i32, h as i32);
            let [r, g, b, a] = list.clear.to_f32();
            gl.clear_color(r * a, g * a, b * a, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.use_program(Some(s.program));
            let globals = Globals { viewport: [w as f32, h as f32], text_contrast: 0.5, pad: 0.0 };
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.globals));
            gl.buffer_data_u8_slice(glow::UNIFORM_BUFFER, bytes(std::slice::from_ref(&globals)), glow::STREAM_DRAW);
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, 0, Some(self.globals));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.atlas));
            let n = list.instances.len();
            if n > 0 {
                gl.bind_vertex_array(Some(self.vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.instances));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&list.instances), glow::STREAM_DRAW);
                gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, n as i32);
                gl.bind_vertex_array(None);
            }
            if s.reset_status.is_some_and(|status| status() != glow::NO_ERROR) {
                return Err(RenderError::DeviceLost);
            }
            match gl.get_error() {
                glow::NO_ERROR => {}
                glow::CONTEXT_LOST => return Err(RenderError::DeviceLost),
                code => return Err(RenderError::Other(err(format!("GL draw: {code:#x}")))),
            }
            if let Some(capture) = crate::capture::current() {
                let pixels = self.read_pixels();
                if pixels.is_empty() { return Err(RenderError::Other(err("GL capture failed"))); }
                capture.submit(w, h, pixels);
            }
        }
        match &self.target {
            Target::Window(surface) => {
                before_swap();
                if changes.is_empty() { surface.swap_buffers(&s.context).map_err(classify) }
                else {
                    let rects: Vec<_> = changes.iter().map(|r| glutin::surface::Rect::new(r.x,h as i32-r.bottom,r.right-r.x,r.bottom-r.y)).collect();
                    surface.swap_buffers_with_damage(&s.context,&rects).map_err(classify)
                }
            },
            Target::Offscreen(..) => Ok(()),
        }
    }
}

fn bytes<T>(data: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), size_of_val(data)) }
}

impl Drop for GlRenderer {
    fn drop(&mut self) {
        let s = &self.shared;
        if !s.has_context() {
            return;
        }
        let gl = &s.gl;
        unsafe {
            gl.delete_vertex_array(self.vao);
            gl.delete_buffer(self.instances);
            gl.delete_buffer(self.globals);
            gl.delete_texture(self.atlas);
            if let Target::Offscreen(fbo, tex) = self.target {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(tex);
            }
            let _ = s.context.make_not_current_in_place();
        }
    }
}

#[cfg(test)]
#[path = "../test/gl.rs"]
mod tests;
