use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vello::peniko::color::palette;
use vello::wgpu::util::{TextureBlitter, TextureBlitterBuilder};
use vello::wgpu::{SurfaceConfiguration, Texture, TextureFormat, TextureUsages, TextureView};
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions};

use super::{build_vello_scene_fitted, RenderScene};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceSize {
    pub width: u32,
    pub height: u32,
}

impl SurfaceSize {
    pub fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self { width, height })
    }
}

#[derive(Debug)]
pub enum WgpuSurfaceError {
    InvalidSize,
    FrameUnavailable(&'static str),
    /// The GPU is reachable but cannot run vello. Reported before any vello
    /// resource exists, so the host gets an error instead of an abort.
    Unsupported(String),
    Vello(vello::Error),
    /// The renderer broke, and not for the first time on this surface.
    Broken,
    Document(crate::format::InvalidFlatbuffer),
}

impl From<crate::format::InvalidFlatbuffer> for WgpuSurfaceError {
    fn from(error: crate::format::InvalidFlatbuffer) -> Self {
        Self::Document(error)
    }
}

/// Vello dispatches and draws indirectly: its first frame creates buffers with
/// `BufferUsages::INDIRECT`. Without `INDIRECT_EXECUTION` wgpu reports a
/// validation error at that point, and the default error handler turns it into
/// a panic inside an `extern "C"` frame — an abort that takes the host app with
/// it (the iOS Simulator's Metal device).
///
/// Checked up front, against what the adapter reports, rather than caught
/// afterwards: a panic across the FFI boundary cannot be recovered, and
/// catching it would also hide genuine bugs.
fn require_vello_downlevel_flags(
    flags: vello::wgpu::DownlevelFlags,
) -> Result<(), WgpuSurfaceError> {
    use vello::wgpu::DownlevelFlags;
    let required = DownlevelFlags::COMPUTE_SHADERS | DownlevelFlags::INDIRECT_EXECUTION;
    let missing = required - flags;
    if missing.is_empty() {
        return Ok(());
    }
    Err(WgpuSurfaceError::Unsupported(format!(
        "this GPU lacks downlevel flags vello requires: {missing:?}"
    )))
}

/// Writes diagnostics where a device QA session can read them: stderr, which
/// `xcrun devicectl` and Console.app both surface, and logcat on Android.
fn diagnostic(line: &str) {
    #[cfg(target_os = "android")]
    super::android_surface::log_line(line);
    #[cfg(not(target_os = "android"))]
    eprintln!("{line}");
}

async fn log_adapter_state(headline: &str, instance: &vello::wgpu::Instance) {
    diagnostic(&format!(
        "[kineto] surface: {headline}. {}",
        describe_adapters(instance).await
    ));
}

impl From<vello::Error> for WgpuSurfaceError {
    fn from(error: vello::Error) -> Self {
        Self::Vello(error)
    }
}

/// A surface Kineto owns end to end: its own target texture and blitter, on a
/// [`Gpu`] it shares with the other surfaces of the process.
///
/// Deliberately *not* `vello::util::RenderSurface` plus `RenderContext`.
/// Vello's `RenderContext::device()` requests a device with
/// `wgpu::Limits::default()`, which an iPad cannot satisfy — on an M1 iPad
/// Pro it fails with:
///
/// ```text
/// Limit 'max_inter_stage_shader_variables' value 16 is better than allowed 15
/// ```
///
/// and every failure comes back as a bare `None`, which vello reports as
/// `NoCompatibleDevice` — indistinguishable from having no GPU at all. The
/// device is fine; the ask was too high. So the device is requested here,
/// against the adapter's own limits, and the rest of the surface state comes
/// with it.
pub struct WgpuRenderSurface<'window> {
    gpu: Arc<Gpu>,
    surface: vello::wgpu::Surface<'window>,
    config: SurfaceConfiguration,
    target_texture: Texture,
    target_view: TextureView,
    blitter: Arc<TextureBlitter>,
    /// Set for the length of a draw. Still set when the next one starts, the
    /// last one panicked.
    drawing: bool,
    /// How many draws panicked.
    panics: u32,
    /// Frames in a row the system had no texture for.
    skipped: u32,
}

/// A document that breaks the renderer every time stops here, rather than
/// costing every other view a new renderer each frame.
const MAX_PANICS: u32 = 3;
/// About two seconds. The system may have no texture for a moment, while a
/// surface changes size for instance; one that never has any is a failure.
const MAX_SKIPPED: u32 = 120;

/// A device and the renderer on it. Setting one up compiles every shader, which
/// takes long enough to see, so a process has one and all its surfaces draw
/// with it.
struct Gpu {
    instance: vello::wgpu::Instance,
    adapter: vello::wgpu::Adapter,
    device: vello::wgpu::Device,
    queue: vello::wgpu::Queue,
    renderer: Mutex<Renderer>,
    /// The copy from vello's target to the screen, per screen format.
    blitters: Mutex<HashMap<TextureFormat, Arc<TextureBlitter>>>,
    lost: Arc<AtomicBool>,
}

static SHARED: Mutex<Option<Arc<Gpu>>> = Mutex::new(None);

impl Gpu {
    /// A device on an adapter of `instance`, one that can present to `surface`
    /// when there is one.
    async fn request(
        instance: &vello::wgpu::Instance,
        surface: Option<&vello::wgpu::Surface<'_>>,
    ) -> Result<Self, WgpuSurfaceError> {
        let adapter = match request_adapter(instance, surface).await {
            Ok(adapter) => adapter,
            Err(error) => {
                log_adapter_state("no adapter", instance).await;
                return Err(error.into());
            }
        };
        Self::on_adapter(instance.clone(), adapter).await
    }

    async fn on_adapter(
        instance: vello::wgpu::Instance,
        adapter: vello::wgpu::Adapter,
    ) -> Result<Self, WgpuSurfaceError> {
        let info = adapter.get_info();
        let downlevel = adapter.get_downlevel_capabilities();
        if let Err(error) = require_vello_downlevel_flags(downlevel.flags) {
            diagnostic(&format!(
                "[kineto] surface: {:?}/{} cannot run vello (downlevel flags {:?})",
                info.backend, info.name, downlevel.flags
            ));
            return Err(error);
        }
        let (device, queue) = match request_device(&adapter).await {
            Ok(pair) => pair,
            Err(error) => {
                diagnostic(&format!(
                    "[kineto] surface: {:?}/{} rejected the device request",
                    info.backend, info.name
                ));
                return Err(error.into());
            }
        };
        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let lost = lost.clone();
            move |_, message| {
                diagnostic(&format!("[kineto] surface: device lost: {message}"));
                lost.store(true, Ordering::Relaxed);
            }
        });
        let renderer = Renderer::new(
            &device,
            RendererOptions {
                use_cpu: false,
                antialiasing_support: AaSupport::area_only(),
                num_init_threads: NonZeroUsize::new(1),
                pipeline_cache: None,
            },
        )?;
        let gpu = Self {
            instance,
            adapter,
            device,
            queue,
            renderer: Mutex::new(renderer),
            blitters: Mutex::default(),
            lost,
        };
        // The format Apple's layers have, and most Android ones the other.
        gpu.blitter(if cfg!(target_vendor = "apple") {
            TextureFormat::Bgra8Unorm
        } else {
            TextureFormat::Rgba8Unorm
        });
        Ok(gpu)
    }

    fn blitter(&self, format: TextureFormat) -> Arc<TextureBlitter> {
        let mut blitters = self.blitters.lock().unwrap_or_else(PoisonError::into_inner);
        blitters
            .entry(format)
            .or_insert_with(|| Arc::new(premultiplying_blitter(&self.device, format)))
            .clone()
    }

    /// Whether nothing can be drawn with it any more: the device is gone, or a
    /// panic left the renderer half way.
    fn is_broken(&self) -> bool {
        self.renderer.is_poisoned() || self.lost.load(Ordering::Relaxed)
    }

    /// The process's device, set up on the first call.
    fn shared() -> Result<Arc<Self>, WgpuSurfaceError> {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(gpu) = shared.as_ref() {
            if !gpu.is_broken() {
                return Ok(gpu.clone());
            }
        }
        let gpu = match shared.take() {
            // The same instance: the surfaces that exist belong to it.
            Some(broken) => pollster::block_on(Self::on_adapter(
                broken.instance.clone(),
                broken.adapter.clone(),
            )),
            None => pollster::block_on(Self::request(&platform_instance(), None)),
        }?;
        let gpu = Arc::new(gpu);
        *shared = Some(gpu.clone());
        Ok(gpu)
    }

    /// The shared device, or one of its own for a surface the shared one cannot
    /// present to.
    fn for_surface<'window>(
        target: impl Fn(
            &vello::wgpu::Instance,
        )
            -> Result<vello::wgpu::Surface<'window>, vello::wgpu::CreateSurfaceError>,
    ) -> Result<(Arc<Self>, vello::wgpu::Surface<'window>), WgpuSurfaceError> {
        match Self::shared() {
            Ok(gpu) => {
                let surface = target(&gpu.instance).map_err(vello::Error::from)?;
                if gpu.adapter.is_surface_supported(&surface) {
                    return Ok((gpu, surface));
                }
            }
            Err(error @ WgpuSurfaceError::Unsupported(_)) => return Err(error),
            // An adapter may only show itself to a surface.
            Err(_) => {}
        }
        let instance = platform_instance();
        let surface = target(&instance).map_err(vello::Error::from)?;
        let gpu = pollster::block_on(Self::request(&instance, Some(&surface)))?;
        Ok((Arc::new(gpu), surface))
    }
}

/// Sets the GPU up ahead of the first surface. Blocks while the shaders compile,
/// so it belongs on a background thread; a surface created meanwhile waits.
pub fn prepare_gpu() -> Result<(), WgpuSurfaceError> {
    Gpu::shared().map(|_| ())
}

/// An instance over the backends this platform draws with.
fn platform_instance() -> vello::wgpu::Instance {
    let backends = if cfg!(target_vendor = "apple") {
        vello::wgpu::Backends::METAL
    } else if cfg!(target_os = "android") {
        vello::wgpu::Backends::VULKAN | vello::wgpu::Backends::GL
    } else {
        vello::wgpu::Backends::from_env().unwrap_or_default()
    };
    vello::wgpu::Instance::new(vello::wgpu::InstanceDescriptor {
        display: None,
        backends,
        flags: vello::wgpu::InstanceFlags::from_build_config().with_env(),
        memory_budget_thresholds: vello::wgpu::MemoryBudgetThresholds::default(),
        backend_options: vello::wgpu::BackendOptions::from_env_or_default(),
    })
}

/// Requests a device the way vello would, but asking only for what this
/// adapter actually offers.
///
/// The features mirror vello's own optional set; the limits are the adapter's,
/// which is the whole fix. An adapter never reports limits it cannot meet, so
/// this cannot ask for too much.
async fn request_device(
    adapter: &vello::wgpu::Adapter,
) -> Result<(vello::wgpu::Device, vello::wgpu::Queue), vello::Error> {
    let optional = vello::wgpu::Features::CLEAR_TEXTURE | vello::wgpu::Features::PIPELINE_CACHE;
    adapter
        .request_device(&vello::wgpu::DeviceDescriptor {
            label: Some("kineto_engine.device"),
            required_features: adapter.features() & optional,
            required_limits: adapter.limits(),
            ..Default::default()
        })
        .await
        .map_err(|error| {
            diagnostic(&format!("[kineto] surface: request_device failed: {error}"));
            vello::Error::NoCompatibleDevice
        })
}

/// Picks an adapter for `surface`, falling back to any adapter at all.
async fn request_adapter(
    instance: &vello::wgpu::Instance,
    surface: Option<&vello::wgpu::Surface<'_>>,
) -> Result<vello::wgpu::Adapter, vello::Error> {
    if let Ok(adapter) =
        vello::wgpu::util::initialize_adapter_from_env_or_default(instance, surface).await
    {
        return Ok(adapter);
    }
    // A surface that matches nothing is worth saying out loud: it means the
    // layer, not the GPU, is the problem.
    if surface.is_some() {
        diagnostic("[kineto] surface: no adapter matched the surface; trying without it");
        if let Ok(adapter) =
            vello::wgpu::util::initialize_adapter_from_env_or_default(instance, None).await
        {
            return Ok(adapter);
        }
    }
    Err(vello::Error::NoCompatibleDevice)
}

/// A copy that multiplies colour by alpha on the way. vello writes straight
/// alpha and the system composites premultiplied, so a plain copy shows every
/// soft edge and translucent fill over the app too light.
fn premultiplying_blitter(device: &vello::wgpu::Device, format: TextureFormat) -> TextureBlitter {
    use vello::wgpu::{BlendComponent, BlendFactor, BlendOperation, BlendState};
    TextureBlitterBuilder::new(device, format)
        .blend_state(BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::SrcAlpha,
                dst_factor: BlendFactor::Zero,
                operation: BlendOperation::Add,
            },
            alpha: BlendComponent::REPLACE,
        })
        .build()
}

/// The first compositing mode that keeps the surface's alpha (ADR-0011).
///
/// `Auto` resolves to `Opaque` where offered, and on Metal that overrides the
/// host's `isOpaque = false`: a translucent background clear would show as a
/// darkened opaque colour and a transparent one as black. Metal's non-opaque
/// mode is named `PostMultiplied`, but it only clears the layer's opaque flag;
/// the pixels stay as [`premultiplying_blitter`] wrote them, which is what
/// Core Animation composites.
fn preferred_alpha_mode(
    available: &[vello::wgpu::CompositeAlphaMode],
) -> vello::wgpu::CompositeAlphaMode {
    use vello::wgpu::CompositeAlphaMode::{Auto, Inherit, PostMultiplied, PreMultiplied};
    [PreMultiplied, PostMultiplied, Inherit]
        .into_iter()
        .find(|mode| available.contains(mode))
        .unwrap_or(Auto)
}

impl<'window> WgpuRenderSurface<'window> {
    /// Sets up the surface `target` creates on the instance it is given.
    pub(crate) fn create(
        size: SurfaceSize,
        target: impl Fn(
            &vello::wgpu::Instance,
        )
            -> Result<vello::wgpu::Surface<'window>, vello::wgpu::CreateSurfaceError>,
    ) -> Result<Self, WgpuSurfaceError> {
        let (gpu, surface) = Gpu::for_surface(target)?;
        let capabilities = surface.get_capabilities(&gpu.adapter);
        let alpha_mode = preferred_alpha_mode(&capabilities.alpha_modes);
        let format = capabilities
            .formats
            .into_iter()
            .find(|it| matches!(it, TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm))
            .ok_or(vello::Error::UnsupportedSurfaceFormat)?;
        let config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width,
            height: size.height,
            present_mode: vello::wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&gpu.device, &config);

        let (target_texture, target_view) = create_targets(size.width, size.height, &gpu.device);
        let blitter = gpu.blitter(format);
        Ok(Self {
            gpu,
            surface,
            config,
            target_texture,
            target_view,
            blitter,
            drawing: false,
            panics: 0,
            skipped: 0,
        })
    }

    /// Moves the surface to a new device after another surface, or the system,
    /// broke the one it was on.
    fn recover(&mut self) -> Result<(), WgpuSurfaceError> {
        let shared = Gpu::shared()?;
        self.gpu = if shared.instance == self.gpu.instance {
            shared
        } else {
            Arc::new(pollster::block_on(Gpu::on_adapter(
                self.gpu.instance.clone(),
                self.gpu.adapter.clone(),
            ))?)
        };
        self.blitter = self.gpu.blitter(self.config.format);
        self.configure();
        Ok(())
    }

    fn configure(&mut self) {
        let device = &self.gpu.device;
        (self.target_texture, self.target_view) =
            create_targets(self.config.width, self.config.height, device);
        self.surface.configure(device, &self.config);
    }

    #[cfg(target_vendor = "apple")]
    /// Creates a renderer from a `CAMetalLayer` pointer.
    ///
    /// # Safety
    ///
    /// `layer` must be a valid `CAMetalLayer`, must outlive the returned
    /// surface, and this must be called on the Apple main thread.
    pub unsafe fn from_ca_metal_layer(
        layer: *mut std::ffi::c_void,
        size: SurfaceSize,
    ) -> Result<WgpuRenderSurface<'static>, WgpuSurfaceError> {
        WgpuRenderSurface::create(size, |instance| unsafe {
            instance
                .create_surface_unsafe(vello::wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        })
    }

    pub fn size(&self) -> SurfaceSize {
        SurfaceSize {
            width: self.config.width,
            height: self.config.height,
        }
    }

    pub fn resize(&mut self, size: SurfaceSize) {
        // Hosts call this on every layout pass, and a new configuration throws
        // away the textures the system still had ready.
        if size == self.size() {
            return;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.configure();
    }

    /// Draws a scene. A frame the system has no texture for is skipped, which
    /// is not an error: the next one is due in a moment.
    pub fn render_scene(&mut self, render_scene: &RenderScene) -> Result<(), WgpuSurfaceError> {
        let size = self.size();
        if SurfaceSize::new(size.width, size.height).is_none() {
            return Err(WgpuSurfaceError::InvalidSize);
        }

        if std::mem::replace(&mut self.drawing, true) {
            self.panics += 1;
        }
        if self.panics >= MAX_PANICS {
            return Err(WgpuSurfaceError::Broken);
        }
        let result = self.draw(render_scene, size);
        self.drawing = false;
        result
    }

    fn draw(
        &mut self,
        render_scene: &RenderScene,
        size: SurfaceSize,
    ) -> Result<(), WgpuSurfaceError> {
        if self.gpu.is_broken() {
            self.recover()?;
        }
        // Asked for before anything is drawn, so a view nobody can see costs
        // no GPU time.
        let Some(frame) = self.next_texture()? else {
            return Ok(());
        };

        // Fit the document to the drawable instead of drawing it 1:1 in the
        // corner.
        let scene = build_vello_scene_fitted(
            render_scene,
            Some((size.width as f64, size.height as f64)),
        );
        let gpu = self.gpu.clone();
        // Another view broke the renderer just now. The next frame recovers.
        let Ok(mut renderer) = gpu.renderer.lock() else {
            return Ok(());
        };
        renderer.render_to_texture(
            &gpu.device,
            &gpu.queue,
            &scene,
            &self.target_view,
            &RenderParams {
                // Straight-alpha clear (ADR-0011); transparent when the
                // document has no background, as before.
                base_color: match render_scene.background {
                    Some([r, g, b, a]) => vello::peniko::Color::from_rgba8(r, g, b, a),
                    None => palette::css::TRANSPARENT,
                },
                width: size.width,
                height: size.height,
                antialiasing_method: AaConfig::Area,
            },
        )?;
        drop(renderer);

        let frame_view = frame
            .texture
            .create_view(&vello::wgpu::TextureViewDescriptor::default());
        let mut encoder =
            gpu.device
                .create_command_encoder(&vello::wgpu::CommandEncoderDescriptor {
                    label: Some("kineto_engine.render_surface.blit"),
                });
        self.blitter
            .copy(&gpu.device, &mut encoder, &self.target_view, &frame_view);
        gpu.queue.submit([encoder.finish()]);
        frame.present();
        Ok(())
    }

    /// The texture to draw the next frame into, or `None` to skip the frame.
    fn next_texture(&mut self) -> Result<Option<vello::wgpu::SurfaceTexture>, WgpuSurfaceError> {
        use vello::wgpu::CurrentSurfaceTexture::{
            Lost, Occluded, Outdated, Success, Suboptimal, Timeout, Validation,
        };
        let mut next = self.surface.get_current_texture();
        if matches!(next, Outdated | Lost) {
            // The window changed under the surface, on a rotation for instance.
            self.surface.configure(&self.gpu.device, &self.config);
            next = self.surface.get_current_texture();
        }
        let reason = match next {
            Success(frame) | Suboptimal(frame) => {
                self.skipped = 0;
                return Ok(Some(frame));
            }
            Occluded => return Ok(None),
            Timeout => "surface timeout",
            Outdated => "surface outdated",
            Lost => return Err(WgpuSurfaceError::FrameUnavailable("surface lost")),
            Validation => return Err(WgpuSurfaceError::FrameUnavailable("surface validation")),
        };
        self.skipped += 1;
        if self.skipped > MAX_SKIPPED {
            return Err(WgpuSurfaceError::FrameUnavailable(reason));
        }
        Ok(None)
    }
}

/// What the instance could see when adapter selection failed.
///
/// `NoCompatibleDevice` on its own says nothing a host can act on — it reads
/// the same whether the backend was compiled out, the surface is bogus, or
/// the device genuinely has no GPU. On an iPad the answer matters, so the
/// adapters are enumerated and described.
async fn describe_adapters(instance: &vello::wgpu::Instance) -> String {
    let adapters = instance
        .enumerate_adapters(vello::wgpu::Backends::all())
        .await;
    if adapters.is_empty() {
        return "no adapters at all — the Metal backend is missing from this \
build, or no GPU is reachable from this process"
            .to_owned();
    }
    let described: Vec<String> = adapters
        .iter()
        .map(|adapter| {
            let info = adapter.get_info();
            format!(
                "{:?}/{} ({:?})",
                info.backend, info.name, info.device_type
            )
        })
        .collect();
    format!("{} adapter(s): {}", described.len(), described.join(", "))
}

fn create_targets(width: u32, height: u32, device: &vello::wgpu::Device) -> (Texture, TextureView) {
    let target_texture = device.create_texture(&vello::wgpu::TextureDescriptor {
        label: Some("kineto_engine.render_surface.target"),
        size: vello::wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: vello::wgpu::TextureDimension::D2,
        usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
        format: TextureFormat::Rgba8Unorm,
        view_formats: &[],
    });
    let target_view = target_texture.create_view(&vello::wgpu::TextureViewDescriptor::default());
    (target_texture, target_view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vello::wgpu::{CompositeAlphaMode, DownlevelFlags};

    #[test]
    fn should_keep_alpha_on_metal_where_auto_would_pick_opaque() {
        // Arrange: what wgpu-hal's Metal surface reports.
        let metal = [
            CompositeAlphaMode::Opaque,
            CompositeAlphaMode::PostMultiplied,
        ];

        // Act
        let mode = preferred_alpha_mode(&metal);

        // Assert
        assert_eq!(mode, CompositeAlphaMode::PostMultiplied);
    }

    #[test]
    fn should_prefer_premultiplied_and_fall_back_to_auto() {
        assert_eq!(
            preferred_alpha_mode(&[
                CompositeAlphaMode::Inherit,
                CompositeAlphaMode::PostMultiplied,
                CompositeAlphaMode::PreMultiplied,
            ]),
            CompositeAlphaMode::PreMultiplied,
        );
        assert_eq!(
            preferred_alpha_mode(&[CompositeAlphaMode::Opaque]),
            CompositeAlphaMode::Auto,
        );
    }

    #[test]
    fn should_reject_adapter_without_indirect_execution() {
        // Arrange: the iOS Simulator's Metal device, which vello cannot drive.
        let flags = DownlevelFlags::COMPUTE_SHADERS | DownlevelFlags::FRAGMENT_WRITABLE_STORAGE;

        // Act
        let result = require_vello_downlevel_flags(flags);

        // Assert
        match result {
            Err(WgpuSurfaceError::Unsupported(message)) => {
                assert!(message.contains("INDIRECT_EXECUTION"), "{message}");
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn should_accept_adapter_with_everything_vello_needs() {
        // Arrange
        let flags = DownlevelFlags::all();

        // Act / Assert
        assert!(require_vello_downlevel_flags(flags).is_ok());
    }

    /// A half-transparent red has to reach the screen as half red, or it shows
    /// too light over the app.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn should_hand_the_system_premultiplied_pixels() {
        use vello::wgpu::*;
        let gpu = Gpu::shared().expect("a GPU");
        let texture = |usage| {
            gpu.device.create_texture(&TextureDescriptor {
                label: None,
                size: Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
            })
        };
        let drawn = texture(TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING);
        let screen = texture(TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC);
        gpu.queue.write_texture(
            drawn.as_image_copy(),
            &[255, 0, 0, 128],
            TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: None },
            drawn.size(),
        );
        let read = gpu.device.create_buffer(&BufferDescriptor {
            label: None,
            size: 256,
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.blitter(TextureFormat::Rgba8Unorm).copy(
            &gpu.device,
            &mut encoder,
            &drawn.create_view(&Default::default()),
            &screen.create_view(&Default::default()),
        );
        encoder.copy_texture_to_buffer(
            screen.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &read,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            screen.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        read.slice(..).map_async(MapMode::Read, |result| result.unwrap());
        gpu.device.poll(PollType::wait_indefinitely()).unwrap();
        assert_eq!(read.slice(..).get_mapped_range()[..4], [128, 0, 0, 128]);
    }
}
