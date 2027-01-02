//! What the user gets to see when no window can be opened. It is mostly the
//! graphics driver, and without a window nothing else could say so.

use rewarp::{capture, report, win32};
use windows::core::{w, HSTRING};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
};

/// Says that it did not work, and sends the log if the user wants that. Without
/// a graphics driver there is nothing in the log that would help.
pub(super) fn tell() {
    // Like the window, this must not be in the way of an update.
    win32::on_quit(|| std::process::exit(1));
    if !capture::has_graphics_card() {
        let text = "Rewarp needs a graphics driver. Install the one for your graphics card, then open Rewarp again.";
        say(text, MB_OK | MB_ICONERROR);
        return;
    }
    let text = "Rewarp could not open its window. Updating your graphics driver may help.\n\nSend a report to the Rewarp team?";
    if say(text, MB_YESNO | MB_ICONERROR) != IDYES {
        return;
    }
    match report::send(&report::prepare(), "The window could not open.", true) {
        Ok(()) => say("Sent. Thanks for helping!", MB_OK | MB_ICONINFORMATION),
        Err(why) => say(&why, MB_OK | MB_ICONERROR),
    };
}

fn say(text: &str, how: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: both texts outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Rewarp"), how | MB_SETFOREGROUND) }
}
