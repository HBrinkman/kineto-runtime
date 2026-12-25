//! The on-screen path on a real Metal device: a `CAMetalLayer` that is in no
//! window, driven through the C ABI like the Swift views drive it.
#![cfg(all(target_os = "macos", feature = "metal-render"))]

use std::ffi::{c_char, c_void, CStr};
use std::time::{Duration, Instant};

use kineto_engine::ffi::c::*;

#[link(name = "QuartzCore", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

fn new_metal_layer() -> *mut c_void {
    unsafe {
        let send: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        send(objc_getClass(c"CAMetalLayer".as_ptr()), sel_registerName(c"new".as_ptr()))
    }
}

fn surface(width: u32, height: u32) -> *mut c_void {
    let mut status = KinetoStatus::Ok;
    let surface = unsafe {
        kineto_surface_create_from_ca_metal_layer(new_metal_layer(), width, height, &mut status)
    };
    let reason = unsafe { CStr::from_ptr(kineto_surface_last_error_message()) };
    assert_eq!(status, KinetoStatus::Ok, "{reason:?}");
    surface
}

fn draw(player: *mut KinetoPlayerHandle, surface: *mut c_void) {
    let status = unsafe { kineto_render(player, surface) };
    let reason = unsafe { CStr::from_ptr(kineto_last_error_message(player)) };
    assert_eq!(status, KinetoStatus::Ok, "{reason:?}");
}

/// Each view used to set up a GPU of its own: every shader compiled again, on
/// the main thread, for every list cell with an animation in it.
#[test]
fn surfaces_share_one_gpu_and_draw_at_any_size() {
    let started = Instant::now();
    assert_eq!(kineto_gpu_prepare(), KinetoStatus::Ok);
    let setup = started.elapsed();

    let bytes = include_bytes!("fixtures/transition_parity.kvk");
    let player = unsafe { kineto_load(bytes.as_ptr(), bytes.len(), std::ptr::null_mut()) };
    let started = Instant::now();
    let surfaces: Vec<_> = (0..4).map(|i| surface(200 + i * 50, 150)).collect();
    let created = started.elapsed() / 4;
    println!("setup {setup:?}, per surface {created:?}");
    assert!(created < Duration::from_millis(100).max(setup / 2), "{created:?} after {setup:?}");

    for step in 0..6 {
        assert_eq!(unsafe { kineto_advance(player, 0.016) }, KinetoStatus::Ok);
        for &surface in &surfaces {
            // Unchanged every other time, as on a layout pass.
            let width = 300 + step / 2 * 20;
            assert_eq!(unsafe { kineto_surface_resize(surface, width, 200) }, KinetoStatus::Ok);
            draw(player, surface);
        }
    }
    for surface in surfaces {
        unsafe { kineto_surface_destroy(surface) };
    }
    // The GPU outlives the last surface.
    let started = Instant::now();
    let last = surface(100, 100);
    assert!(started.elapsed() < Duration::from_millis(100).max(setup / 2));
    draw(player, last);
    unsafe {
        kineto_surface_destroy(last);
        kineto_destroy(player);
    }
}
