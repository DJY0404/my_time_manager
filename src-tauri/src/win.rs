//! 윈도우 전용 코드는 이 모듈에만 둔다.

use tauri::WebviewWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, MessageBoxW, SetWindowPos, ShowWindow, HWND_TOP, HWND_TOPMOST, MB_ICONERROR, MB_OK, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
};

/// 입력 포커스를 빼앗지 않고 창을 맨 앞에 띄운다.
pub fn show_without_focus(window: &WebviewWindow) {
    // 할 일 창은 앞에 띄우기만 하고 항상 위에 고정하지는 않는다.
    let level = if window.label() == "main" { HWND_TOP } else { HWND_TOPMOST };
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            if IsIconic(hwnd.0 as _) != 0 {
                ShowWindow(hwnd.0 as _, SW_SHOWNOACTIVATE);
            }
            SetWindowPos(
                hwnd.0 as _,
                level,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

/// 화면을 띄울 수 없을 때 쓰는 기본 오류 창.
pub fn error_box(message: &str) {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(message), wide("할 일 시간 알리미"));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}
