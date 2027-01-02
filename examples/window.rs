//! An empty window without any library but Windows itself.
#![windows_subsystem = "windows"]

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostQuitMessage, RegisterClassW, TranslateMessage,
    CW_USEDEFAULT, MSG, WINDOW_EX_STYLE, WM_DESTROY, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

extern "system" fn answer(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if message == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, message, w, l)
    }
}

fn main() -> Result<()> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW { lpfnWndProc: Some(answer), hInstance: module.into(), lpszClassName: w!("Empty"), ..Default::default() };
        RegisterClassW(&class);
        let (at, style) = (CW_USEDEFAULT, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("Empty"), w!("Empty window"), style, at, at, 640, 400, None, None, module, None)?;
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}
