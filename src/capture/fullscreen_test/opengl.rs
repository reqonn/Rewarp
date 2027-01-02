//! The test game as OpenGL draws it: Minecraft and many older games do.

use std::ffi::CStr;

use windows::core::s;
use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC};
use windows::Win32::Graphics::OpenGL::*;

use super::*;

/// Waits for so many pictures of the screen with each picture.
type SwapInterval = unsafe extern "system" fn(i32) -> i32;

/// Shows its pictures until `end`, with a `pause` after each one.
///
/// Safety: `window` is one of this thread, and nothing else draws in it.
pub(super) unsafe fn play(window: HWND, wait_for_screen: bool, pause: Duration, end: Instant) {
    let dc = GetDC(window);
    let wish = PIXELFORMATDESCRIPTOR {
        nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
        iPixelType: PFD_TYPE_RGBA,
        cColorBits: 32,
        cDepthBits: 24,
        ..Default::default()
    };
    SetPixelFormat(dc, ChoosePixelFormat(dc, &wish), &wish).unwrap();
    let context = wglCreateContext(dc).unwrap();
    wglMakeCurrent(dc, context).unwrap();
    println!("  game: OpenGL on {}", CStr::from_ptr(glGetString(GL_RENDERER).cast()).to_string_lossy());
    if let Some(set) = wglGetProcAddress(s!("wglSwapIntervalEXT")) {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, SwapInterval>(set)(i32::from(wait_for_screen));
    }
    let (mut frame, mut msg, start) = (0_u32, MSG::default(), Instant::now());
    while Instant::now() < end {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
        let [red, green, blue, solid] = colour_of(frame);
        glClearColor(red, green, blue, solid);
        glClear(GL_COLOR_BUFFER_BIT);
        SwapBuffers(dc).unwrap();
        frame += 1;
        std::thread::sleep(pause);
    }
    println!("  game: {:.0} pictures a second", f64::from(frame) / start.elapsed().as_secs_f64());
    let _ = wglMakeCurrent(None, None);
    let _ = wglDeleteContext(context);
    ReleaseDC(window, dc);
}
