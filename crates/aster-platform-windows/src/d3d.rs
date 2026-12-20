use crate::err;
use crate::window::{FrameSync, Win32Window};
use aster_gfx::atlas::Slot;
use aster_gfx::render::{DrawList, Instance};
use aster_platform::{PlatformError, RenderError, Renderer, Window};
use std::cell::Cell;
use std::rc::Rc;
use std::thread::ThreadId;
use windows::core::{Interface, HRESULT, PCSTR};
use windows_core::Owned;
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, DXGI_STATUS_OCCLUDED};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObjectEx;

static VS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui_vs.cso"));
static PS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ui_ps.cso"));

#[repr(C)]
struct Globals {
    viewport: [f32; 2],
    text_contrast: f32,
    _pad: f32,
}

impl Globals {
    fn bytes(&self) -> &[u8] {
        const {
            assert!(size_of::<Globals>() == 16);
            assert!(std::mem::offset_of!(Globals, viewport) == 0);
            assert!(std::mem::offset_of!(Globals, text_contrast) == 8);
            assert!(std::mem::offset_of!(Globals, _pad) == 12);
        }
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(self).cast(), size_of::<Self>()) }
    }
}

fn instance_bytes(instances: &[Instance]) -> &[u8] {
    const {
        assert!(size_of::<Instance>() == 64);
        assert!(std::mem::offset_of!(Instance, rect) == 0);
        assert!(std::mem::offset_of!(Instance, uv) == 16);
        assert!(std::mem::offset_of!(Instance, clip) == 32);
        assert!(std::mem::offset_of!(Instance, color) == 48);
        assert!(std::mem::offset_of!(Instance, radius) == 52);
        assert!(std::mem::offset_of!(Instance, border) == 56);
        assert!(std::mem::offset_of!(Instance, kind) == 60);
    }
    unsafe { std::slice::from_raw_parts(instances.as_ptr().cast(), std::mem::size_of_val(instances)) }
}

#[derive(Clone)]
struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
}

pub struct D3dDevice {
    gpu: Gpu,
    render_thread: Cell<Option<ThreadId>>,
    pub warp: bool,
}

pub(crate) struct Composition {
    device: IDCompositionDesktopDevice,
    _target: IDCompositionTarget,
    visual: IDCompositionVisual2,
}

impl Composition {
    fn new(hwnd: windows::Win32::Foundation::HWND) -> Result<Self, PlatformError> {
        unsafe {
            let device: IDCompositionDesktopDevice = DCompositionCreateDevice2(None::<&windows::core::IUnknown>).map_err(err)?;
            let target = device.CreateTargetForHwnd(hwnd, true).map_err(err)?;
            let visual = device.CreateVisual().map_err(err)?;
            target.SetRoot(&visual).map_err(err)?;
            Ok(Self { device, _target: target, visual })
        }
    }

    unsafe fn show(&self, swap: &IDXGISwapChain2) -> Result<(), PlatformError> {
        self.visual.SetContent(swap).map_err(err)?;
        self.device.Commit().map_err(err)?;
        self.device.WaitForCommitCompletion().map_err(err)
    }
}

struct FlushOnDrop(ID3D11DeviceContext);

impl Drop for FlushOnDrop {
    fn drop(&mut self) {
        unsafe {
            self.0.ClearState();
            self.0.Flush();
        }
    }
}

struct Scene<T, V> {
    texture: T,
    view: Option<V>,
}

impl<T, V> Scene<T, V> {
    fn new(texture: T, create_view: impl FnOnce(&T) -> Result<V, PlatformError>) -> Result<Self, PlatformError> {
        let view = create_view(&texture)?;
        Ok(Self { texture, view: Some(view) })
    }
}

pub struct D3dRenderer {
    dev: Gpu,
    waitable: Owned<HANDLE>,
    swap: IDXGISwapChain2,
    hwnd: HWND,
    shown: bool,
    scene: Option<Scene<ID3D11Texture2D, ID3D11RenderTargetView>>,
    frames: aster_gfx::damage::Frames,
    instances: UploadBuffer,
    capacity: usize,
    small_frames: u8,
    globals: UploadBuffer,
    atlas_size: u32,
    atlas: ID3D11Texture2D,
    atlas_srv: ID3D11ShaderResourceView,
    size: (u32, u32),
    requested: (u32, u32),
    sync: Rc<FrameSync>,
    _flush: FlushOnDrop,
}

fn texture(device: &ID3D11Device, size: u32) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView), PlatformError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size,
        Height: size,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let (mut tex, mut srv) = (None, None);
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut tex)).map_err(err)?;
        let tex = tex.unwrap();
        device.CreateShaderResourceView(&tex, None, Some(&mut srv)).map_err(err)?;
        Ok((tex, srv.unwrap()))
    }
}

fn resize_instances<T>(capacity: &mut usize, storage: &mut T, small: &mut u8, n: usize, allocate: impl FnOnce(usize) -> Result<T, PlatformError>) -> Result<(), PlatformError> {
    let target = n.saturating_mul(2).max(16_384);
    if *capacity >= target.saturating_mul(2) {
        *small += 1;
        if *small == 60 {
            *small = 0;
            if let Ok(replacement) = allocate(target) {
                *storage = replacement;
                *capacity = target;
            }
        }
        Ok(())
    } else {
        *small = 0;
        grow(capacity, storage, n, allocate)
    }
}

fn grow<T>(capacity: &mut usize, storage: &mut T, n: usize, allocate: impl FnOnce(usize) -> Result<T, PlatformError>) -> Result<(), PlatformError> {
    if n > *capacity {
        let next = n.checked_next_power_of_two().ok_or_else(buffer_too_large)?;
        *storage = allocate(next)?;
        *capacity = next;
    }
    Ok(())
}

fn buffer_too_large() -> PlatformError { PlatformError::new(-1, "graphics buffer too large") }

fn upload_box(size: u32, slot: Slot, bytes: usize) -> Option<D3D11_BOX> {
    let pitch = slot.w.checked_mul(4)?;
    if pitch == 0 || slot.h == 0 || slot.x.checked_add(slot.w)? > size || slot.y.checked_add(slot.h)? > size
        || (pitch as usize).checked_mul(slot.h as usize)? > bytes { return None; }
    Some(D3D11_BOX { left: slot.x, top: slot.y, front: 0, right: slot.x + slot.w, bottom: slot.y + slot.h, back: 1 })
}

fn update(ctx: &ID3D11DeviceContext, tex: &ID3D11Texture2D, size: u32, slot: Slot, rgba: &[u8]) {
    let Some(b) = upload_box(size, slot, rgba.len()) else { return };
    unsafe {
        ctx.UpdateSubresource(tex, 0, Some(&b), rgba.as_ptr().cast(), slot.w * 4, 0);
    }
}

const SWAP_FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

fn create_device(driver: D3D_DRIVER_TYPE) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut ctx) = (None, None);
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            if driver == D3D_DRIVER_TYPE_WARP { D3D11_CREATE_DEVICE_BGRA_SUPPORT } else { D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS },
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
    }
    Ok((device.unwrap(), ctx.unwrap()))
}

struct UploadBuffer {
    resource: ID3D11Buffer,
    byte_width: u32,
}

fn buffer(device: &ID3D11Device, bytes: usize, bind: D3D11_BIND_FLAG) -> Result<UploadBuffer, PlatformError> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes.try_into().map_err(|_| buffer_too_large())?,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut b = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut b)).map_err(err)? };
    Ok(UploadBuffer { resource: b.unwrap(), byte_width: desc.ByteWidth })
}

impl D3dDevice {
    fn new(warp: bool) -> Result<Self, PlatformError> {
        let _span = tracing::info_span!("d3d_device", warp).entered();
        let (device, ctx) = create_device(if warp { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE }).map_err(err)?;
        unsafe {
            let (mut vs, mut ps, mut layout) = (None, None, None);
            device.CreateVertexShader(VS, None, Some(&mut vs)).map_err(err)?;
            device.CreatePixelShader(PS, None, Some(&mut ps)).map_err(err)?;
            let el = |name: &'static [u8], format: DXGI_FORMAT, offset: u32| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr()),
                SemanticIndex: 0,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            };
            let elements = [
                el(b"RECT\0", DXGI_FORMAT_R32G32B32A32_FLOAT, 0),
                el(b"UV\0", DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
                el(b"CLIP\0", DXGI_FORMAT_R32G32B32A32_FLOAT, 32),
                el(b"COLOR\0", DXGI_FORMAT_R8G8B8A8_UNORM, 48),
                el(b"PARAMS\0", DXGI_FORMAT_R32G32_FLOAT, 52),
                el(b"KIND\0", DXGI_FORMAT_R32_UINT, 60),
            ];
            device.CreateInputLayout(&elements, VS, Some(&mut layout)).map_err(err)?;
            let mut sampler = None;
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&sd, Some(&mut sampler)).map_err(err)?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&bd, Some(&mut blend)).map_err(err)?;
            let rd = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: true.into(), ..Default::default() };
            let mut raster = None;
            device.CreateRasterizerState(&rd, Some(&mut raster)).map_err(err)?;
            let gpu = Gpu {
                device,
                ctx,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                layout: layout.unwrap(),
                sampler: sampler.unwrap(),
                blend: blend.unwrap(),
                raster: raster.unwrap(),
            };
            Ok(Self { gpu, render_thread: Cell::new(None), warp })
        }
    }

    fn bind_to_current_thread(&self) -> Result<(), PlatformError> {
        let me = std::thread::current().id();
        let owner = *self.render_thread.get().get_or_insert(me);
        self.render_thread.set(Some(owner));
        if owner != me {
            return Err(PlatformError::new(-1, "the graphics device already renders on another thread"));
        }
        Ok(())
    }
}

fn device_lost(code: HRESULT) -> bool {
    code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET || code == DXGI_ERROR_DEVICE_HUNG
}

fn resize_to(size: &mut (u32, u32), wanted: (u32, u32), apply: impl FnOnce() -> Result<(), PlatformError>) -> Result<(), PlatformError> {
    if *size != wanted {
        apply()?;
        *size = wanted;
    }
    Ok(())
}

impl D3dRenderer {
    fn write(&self, buf: &UploadBuffer, data: &[u8]) -> Result<(), PlatformError> {
        if data.len() > buf.byte_width as usize { return Err(buffer_too_large()); }
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.dev.ctx.Map(&buf.resource, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m)).map_err(err)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), m.pData.cast(), data.len());
            self.dev.ctx.Unmap(&buf.resource, 0);
        }
        Ok(())
    }

    fn classify(&self, e: PlatformError) -> RenderError {
        if device_lost(HRESULT(e.code as i32)) || unsafe { self.dev.device.GetDeviceRemovedReason() }.is_err() {
            RenderError::DeviceLost
        } else {
            RenderError::Other(e)
        }
    }

    fn draw(&mut self, list: &DrawList, dirty: &[aster_gfx::damage::Bounds]) -> Result<bool, PlatformError> {
        unsafe {
            let (width, height) = self.requested;
            resize_to(&mut self.size, self.requested, || {
                self.scene = None;
                self.dev.ctx.OMSetRenderTargets(None, None);
                self.dev.ctx.Flush();
                self.swap.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, SWAP_FLAGS).map_err(err)
            })?;
            let waitable = self.sync.waitable.get();
            if !self.sync.waited.replace(false) && !waitable.is_invalid() {
                WaitForSingleObjectEx(waitable, 100, true);
            }
            let back: ID3D11Texture2D = self.swap.GetBuffer(0).map_err(err)?;
            if self.scene.is_none() {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                back.GetDesc(&mut desc);
                desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
                desc.MiscFlags = 0;
                let missing = || err(windows::Win32::Foundation::E_FAIL.into());
                let mut texture = None;
                self.dev.device.CreateTexture2D(&desc, None, Some(&mut texture)).map_err(err)?;
                self.scene = Some(Scene::new(texture.ok_or_else(missing)?, |texture| {
                    let mut view = None;
                    self.dev.device.CreateRenderTargetView(texture, None, Some(&mut view)).map_err(err)?;
                    view.ok_or_else(missing)
                })?);
            }
            let n = list.instances.len();
            if n > 0 {
                self.write(&self.instances, instance_bytes(&list.instances))?;
            }
            let (w, h) = self.size;
            self.write(&self.globals, Globals { viewport: [w as f32, h as f32], text_contrast: 0.5, _pad: 0.0 }.bytes())?;

            let d = &self.dev;
            let ctx = &d.ctx;
            let scene = self.scene.as_ref().unwrap();
            ctx.OMSetRenderTargets(Some(std::slice::from_ref(&scene.view)), None);
            let [r, g, b, a] = list.clear.to_f32();
            ctx.ClearRenderTargetView(scene.view.as_ref().unwrap(), &[r * a, g * a, b * a, a]);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
            ctx.RSSetState(&d.raster);
            ctx.OMSetBlendState(&d.blend, None, u32::MAX);
            ctx.IASetInputLayout(&d.layout);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            let stride = size_of::<Instance>() as u32;
            ctx.IASetVertexBuffers(0, 1, Some(&Some(self.instances.resource.clone())), Some(&stride), Some(&0));
            ctx.VSSetShader(&d.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.globals.resource.clone())]));
            ctx.PSSetShader(&d.ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.globals.resource.clone())]));
            ctx.PSSetShaderResources(0, Some(&[Some(self.atlas_srv.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(d.sampler.clone())]));
            if n > 0 {
                ctx.DrawInstanced(4, n as u32, 0, 0);
            }
            let scene = &scene.texture;
            ctx.OMSetRenderTargets(None,None);
            let mut rects = Vec::with_capacity(dirty.len());
            if dirty.is_empty() { ctx.CopyResource(&back,scene); }
            else {
                for r in dirty {
                    let region = D3D11_BOX { left: r.x as u32, top: r.y as u32, front: 0, right: r.right as u32, bottom: r.bottom as u32, back: 1 };
                    ctx.CopySubresourceRegion(&back,0,region.left,region.top,0,scene,0,Some(&region));
                    rects.push(windows::Win32::Foundation::RECT { left: r.x,top: r.y,right: r.right,bottom: r.bottom });
                }
            }
            if let Some(path) = capture_path() { self.capture(path)?; }
            let params = DXGI_PRESENT_PARAMETERS { DirtyRectsCount: rects.len() as u32, pDirtyRects: if rects.is_empty() { std::ptr::null_mut() } else { rects.as_mut_ptr() }, ..Default::default() };
            let status = self.swap.Present1(1, DXGI_PRESENT(0),&params);
            status.ok().map_err(err)?;
            if status == DXGI_STATUS_OCCLUDED && capture_path().is_none() {
                self.sync.wait_for_visibility(self.hwnd, &self.swap);
            }
            if !self.shown {
                if let Some(c) = self.sync.composition.borrow().as_ref() {
                    c.show(&self.swap)?;
                }
                self.shown = true;
            }
            Ok(status != DXGI_STATUS_OCCLUDED)
        }
    }

    unsafe fn capture(&self, path: &std::path::Path) -> Result<(), PlatformError> {
        use aster_platform::capture::Capture;
        static CAPTURE: std::sync::OnceLock<Capture> = std::sync::OnceLock::new();
        capture_frame(&CAPTURE, || {
            let path = path.to_owned();
            Capture::start(None, move |frame| {
                publish_capture(&path, frame).inspect_err(|error| tracing::error!("capture write failed: {error}")).is_ok()
            }, |ok| std::process::exit(i32::from(!ok))).unwrap_or_else(|error| {
                tracing::error!("capture unavailable: {error}");
                std::process::exit(1)
            })
        }, || self.copy_frame())
    }

    unsafe fn copy_frame(&self) -> Result<Option<aster_platform::capture::Frame>, PlatformError> {
        let back = &self.scene.as_ref().unwrap().texture;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        self.dev.device.CreateTexture2D(&desc, None, Some(&mut staging)).map_err(err)?;
        let Some(staging) = staging else { return Ok(None) };
        self.dev.ctx.CopyResource(&staging, back);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        self.dev.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).map_err(err)?;
        let (w, h) = (desc.Width as usize, desc.Height as usize);
        let mut raw = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let row = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w * 4);
            raw.extend_from_slice(row);
        }
        self.dev.ctx.Unmap(&staging, 0);
        Ok(Some(aster_platform::capture::Frame { width: desc.Width, height: desc.Height, pixels: raw }))
    }
}

fn capture_frame(capture: &std::sync::OnceLock<aster_platform::capture::Capture>,
    start: impl FnOnce() -> aster_platform::capture::Capture,
    copy: impl FnOnce() -> Result<Option<aster_platform::capture::Frame>, PlatformError>) -> Result<(), PlatformError> {
    let capture = capture.get_or_init(start);
    let Some(frame) = copy()? else { return Ok(()) };
    capture.submit(frame.width, frame.height, frame.pixels);
    Ok(())
}

pub fn capture_path() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("ASTER_CAPTURE").map(Into::into)).as_deref()
}

pub fn hidden() -> bool {
    capture_path().is_some() || std::env::var_os("ASTER_HIDDEN").is_some()
}

fn publish_capture(path: &std::path::Path, frame: aster_platform::capture::Frame) -> std::io::Result<()> {
    let aster_platform::capture::Frame { width, height, pixels } = frame;
    let png = aster_platform::capture::top_down_bgra(width, height, &pixels)?;
    aster_platform::atomic_file::write::<crate::Windows>(path, &png)
}

fn release_frame(ctx: &ID3D11DeviceContext) {
    unsafe { ctx.ClearState(); }
}

impl Drop for D3dRenderer {
    fn drop(&mut self) {
        release_frame(&self.dev.ctx);
        if self.sync.waitable.get() == *self.waitable {
            self.sync.waitable.set(HANDLE::default());
            self.sync.waited.set(false);
        }
    }
}

impl Renderer for D3dRenderer {
    type Window = Win32Window;
    type Device = D3dDevice;

    fn device_lost(device: &D3dDevice) -> bool {
        unsafe { device.gpu.device.GetDeviceRemovedReason() }.is_err()
    }

    fn device(software: bool) -> Result<D3dDevice, PlatformError> {
        D3dDevice::new(software)
    }

    fn new(dev: &D3dDevice, window: &Win32Window, atlas_size: u32) -> Result<Self, PlatformError> {
        let _span = tracing::info_span!("renderer_new", warp = dev.warp).entered();
        dev.bind_to_current_thread()?;
        let device = &dev.gpu.device;
        unsafe {
            let dxgi: IDXGIDevice = device.cast().map_err(err)?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter().map_err(err)?.GetParent().map_err(err)?;
            let (w, h) = window.size();
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w.max(1),
                Height: h.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: SWAP_FLAGS.0 as u32,
                ..Default::default()
            };
            let swap: IDXGISwapChain2 = factory.CreateSwapChainForComposition(device, &desc, None).map_err(err)?.cast().map_err(err)?;
            swap.SetMaximumFrameLatency(1).map_err(err)?;
            let waitable = Owned::new(swap.GetFrameLatencyWaitableObject());

            if window.sync.composition.borrow().is_none() {
                *window.sync.composition.borrow_mut() = Some(Composition::new(window.hwnd())?);
            }

            let capacity = 16 * 1024;
            let instances = buffer(device, capacity * size_of::<Instance>(), D3D11_BIND_VERTEX_BUFFER)?;
            let globals = buffer(device, size_of::<Globals>(), D3D11_BIND_CONSTANT_BUFFER)?;
            let (atlas, atlas_srv) = texture(device, atlas_size)?;

            window.sync.waitable.set(*waitable);
            window.sync.waited.set(false);
            tracing::info!(warp = dev.warp, "renderer ready");
            Ok(Self {
                dev: dev.gpu.clone(),
                waitable,
                swap,
                hwnd: window.hwnd(),
                shown: false,
                scene: None,
                frames: Default::default(),
                instances,
                capacity,
                small_frames: 0,
                globals,
                atlas_size,
                atlas,
                atlas_srv,
                size: (w.max(1), h.max(1)),
                requested: (w.max(1), h.max(1)),
                sync: window.sync.clone(),
                _flush: FlushOnDrop(dev.gpu.ctx.clone()),
            })
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.requested = (width.max(1), height.max(1));
    }

    fn upload(&mut self, slot: Slot, rgba: &[u8]) {
        update(&self.dev.ctx, &self.atlas, self.atlas_size, slot, rgba);
    }

    fn render(&mut self, list: &DrawList) -> Result<(), RenderError> {
        let _span = tracing::trace_span!("render", n = list.instances.len()).entered();
        let mut frames = std::mem::take(&mut self.frames);
        let force = self.sync.exposed.replace(false) || !self.shown || capture_path().is_some();
        let result = aster_platform::presentation::visit(&mut frames, list, self.requested, force, |dirty| {
            let device = &self.dev.device;
            if self.small_frames == 59 {
                unsafe { self.dev.ctx.IASetVertexBuffers(0, 1, Some(&None), Some(&0), Some(&0)); }
            }
            resize_instances(&mut self.capacity, &mut self.instances, &mut self.small_frames, list.instances.len(), |capacity| {
                buffer(device, capacity.checked_mul(size_of::<Instance>()).ok_or_else(buffer_too_large)?, D3D11_BIND_VERTEX_BUFFER)
            })?;
            if let Some(dirty) = dirty { return self.draw(list, dirty); }
            self.sync.skipped.set(true);
            Ok(true)
        });
        self.frames = frames;
        result.map_err(|e| self.classify(e))
    }
}

#[cfg(test)]
#[path = "../test/d3d.rs"]
mod tests;
