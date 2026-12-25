//! What the C ABI promises every SDK built on it: the same answers and the same
//! reasons on each platform.

use std::ffi::{c_char, CStr, CString};
use std::ptr;

use kineto_engine::ffi::c::{
    kineto_advance, kineto_destroy, kineto_get_transition_progress, kineto_is_playing,
    kineto_last_error_message, kineto_load, kineto_load_last_error_message, kineto_pause,
    kineto_play, kineto_pointer_moved, kineto_set_bool, kineto_set_trigger,
    kineto_take_fired_audio_events, KinetoPlayerHandle, KinetoStatus,
};

const SOUNDS: &[u8] = include_bytes!("fixtures/sounds_demo.kvk");
/// Square `icon` in group `button` at (400,200), Enter and Exit on both.
const HOVER: &[u8] = include_bytes!(
    "../../../runtimes/swift/KinetoRuntime/Tests/KinetoRuntimeTests/Fixtures/hover.kvk"
);

fn text(message: *const c_char) -> String {
    unsafe { CStr::from_ptr(message) }
        .to_str()
        .unwrap()
        .to_owned()
}

fn load(bytes: &[u8]) -> (*mut KinetoPlayerHandle, KinetoStatus, String) {
    let mut status = KinetoStatus::Ok;
    let player = unsafe { kineto_load(bytes.as_ptr(), bytes.len(), &mut status) };
    (player, status, text(kineto_load_last_error_message()))
}

#[test]
fn a_document_that_does_not_load_says_why() {
    let (player, status, reason) = load(b"");
    assert!(player.is_null());
    assert_eq!(status, KinetoStatus::LoadFailed);
    assert_eq!(reason, "the document is empty");

    let (player, status, reason) = load(b"<html>404 not found</html>");
    assert!(player.is_null());
    assert_eq!(status, KinetoStatus::LoadFailed);
    assert!(!reason.is_empty() && reason != "the document is empty");

    let (player, status, reason) = load(SOUNDS);
    assert_eq!(status, KinetoStatus::Ok);
    assert_eq!(reason, "", "a success leaves no old reason behind");
    unsafe { kineto_destroy(player) };
}

#[test]
fn a_wrong_kind_of_input_is_not_called_unknown() {
    let (player, ..) = load(SOUNDS);
    let machine = CString::new("machine-button").unwrap();
    let press = CString::new("press").unwrap();
    let status = unsafe { kineto_set_bool(player, machine.as_ptr(), press.as_ptr(), true) };
    assert_eq!(status, KinetoStatus::InvalidArgument);
    assert_eq!(
        text(unsafe { kineto_last_error_message(player) }),
        "Input \"press\" is a trigger, not a bool"
    );
    unsafe { kineto_destroy(player) };
}

#[test]
fn progress_is_zero_before_the_first_frame_and_an_error_only_for_an_unknown_machine() {
    let (player, ..) = load(SOUNDS);
    let progress = |id: &str| {
        let id = CString::new(id).unwrap();
        let mut status = KinetoStatus::RenderFailed;
        let value = unsafe { kineto_get_transition_progress(player, id.as_ptr(), &mut status) };
        (value, status)
    };
    assert_eq!(progress("machine-button"), (0.0, KinetoStatus::Ok));
    assert_eq!(progress("nope"), (0.0, KinetoStatus::InvalidArgument));
    assert!(text(unsafe { kineto_last_error_message(player) }).contains("nope"));
    unsafe { kineto_destroy(player) };
}

#[test]
fn a_new_player_plays_until_it_is_paused() {
    let (player, ..) = load(SOUNDS);
    unsafe {
        assert!(kineto_is_playing(player));
        assert_eq!(kineto_pause(player), KinetoStatus::Ok);
        assert!(!kineto_is_playing(player));
        assert_eq!(kineto_play(player), KinetoStatus::Ok);
        assert!(kineto_is_playing(player));
        kineto_destroy(player);
        assert!(!kineto_is_playing(ptr::null()));
    }
}

#[test]
fn a_move_reports_how_many_listeners_fired() {
    let (player, ..) = load(HOVER);
    let moved = |x, y| {
        let mut fired = u32::MAX;
        let status = unsafe { kineto_pointer_moved(player, x, y, &mut fired) };
        assert_eq!(status, KinetoStatus::Ok);
        fired
    };
    assert_eq!(moved(410.0, 210.0), 2, "enters the icon and its group");
    assert_eq!(moved(411.0, 211.0), 0, "still over both");
    assert_eq!(moved(790.0, 590.0), 2, "leaves both");
    unsafe {
        assert_eq!(
            kineto_pointer_moved(player, 0.0, 0.0, ptr::null_mut()),
            KinetoStatus::Ok
        );
        kineto_destroy(player);
    }
}

/// A host that plays no sound never collects the firings.
#[test]
fn sounds_nobody_collects_do_not_pile_up() {
    let (player, ..) = load(SOUNDS);
    let machine = CString::new("machine-button").unwrap();
    let press = CString::new("press").unwrap();
    for _ in 0..2_000 {
        unsafe {
            kineto_set_trigger(player, machine.as_ptr(), press.as_ptr());
            for _ in 0..4 {
                kineto_advance(player, 0.5);
            }
        }
    }
    let mut count = 0;
    unsafe { kineto_take_fired_audio_events(player, &mut count) };
    assert_eq!(count, 256);
    unsafe { kineto_destroy(player) };
}
