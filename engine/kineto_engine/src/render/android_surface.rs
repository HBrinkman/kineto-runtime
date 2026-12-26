use std::ffi::{c_char, c_void, CString};
use std::ptr::NonNull;

use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

use super::{RenderScene, SurfaceSize, WgpuRenderSurface, WgpuSurfaceError};

#[link(name = "log")]
extern "C" {
    fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
}

/// Writes to logcat. Rust's stderr goes nowhere on Android, so anything meant for
/// a QA session has to come through here.
pub(crate) fn log_line(line: &str) {
    const ANDROID_LOG_ERROR: i32 = 6;
    let text = CString::new(line.replace('\0', " ")).unwrap_or_default();
    unsafe { __android_log_write(ANDROID_LOG_ERROR, c"kineto".as_ptr(), text.as_ptr()) };
}

#[derive(Debug)]
pub enum AndroidSurfaceError {
    InvalidWindow,
    Wgpu(WgpuSurfaceError),
}

impl From<WgpuSurfaceError> for AndroidSurfaceError {
    fn from(error: WgpuSurfaceError) -> Self {
        Self::Wgpu(error)
    }
}

pub struct AndroidRenderSurface {
    // Before the window: a surface is torn down while its window is still held.
    surface: WgpuRenderSurface<'static>,
    _window: Window,
}

/// A reference to an `ANativeWindow`, given up on drop.
struct Window(NonNull<ndk_sys::ANativeWindow>);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { ndk_sys::ANativeWindow_release(self.0.as_ptr()) };
    }
}

impl AndroidRenderSurface {
    /// Creates a renderer from an Android `ANativeWindow` pointer.
    ///
    /// # Safety
    ///
    /// `window` must point to a live `ANativeWindow`. The returned surface
    /// acquires its own reference and releases it on drop.
    pub unsafe fn from_anative_window(
        window: *mut c_void,
        size: SurfaceSize,
    ) -> Result<Self, AndroidSurfaceError> {
        let window = NonNull::new(window.cast::<ndk_sys::ANativeWindow>())
            .ok_or(AndroidSurfaceError::InvalidWindow)?;
        unsafe { ndk_sys::ANativeWindow_acquire(window.as_ptr()) };
        // From here on dropping it releases the reference, on every way out.
        let window = Window(window);

        let surface = WgpuRenderSurface::create(size, |instance| {
            let target = vello::wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(
                    window.0.cast::<c_void>(),
                )),
            };
            unsafe { instance.create_surface_unsafe(target) }
        })?;

        Ok(Self {
            surface,
            _window: window,
        })
    }

    pub fn resize(&mut self, size: SurfaceSize) {
        self.surface.resize(size);
    }

    pub fn render_scene(&mut self, render_scene: &RenderScene) -> Result<(), WgpuSurfaceError> {
        self.surface.render_scene(render_scene)
    }
}
