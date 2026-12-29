//! 윈도우 전용 코드는 이 모듈에만 둔다.
//!
//! 창을 띄우고 숨기는 일은 모두 여기 함수로 한다. Tauri의 show/hide는 자기가 기억하는 상태와
//! 같으면 아무것도 하지 않아서, 여기서 띄운 창을 Tauri로 숨기면 숨겨지지 않는다.

use tauri::WebviewWindow;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, MessageBoxW, SetWindowPos, ShowWindow, HWND_TOP, HWND_TOPMOST, MB_ICONERROR, MB_OK, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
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

/// 마지막 키보드·마우스 입력 뒤로 지난 시간(초)
pub fn idle_seconds() -> i64 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if GetLastInputInfo(&mut info) == 0 {
            return 0;
        }
        i64::from(GetTickCount().wrapping_sub(info.dwTime) / 1000)
    }
}

/// 게임, 영상, 발표처럼 전체 화면을 쓰는 중인지
pub fn fullscreen() -> bool {
    let mut state = 0;
    let ok = unsafe { SHQueryUserNotificationState(&mut state) } == 0;
    ok && matches!(state, QUNS_BUSY | QUNS_PRESENTATION_MODE | QUNS_RUNNING_D3D_FULL_SCREEN)
}

pub fn hide(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            ShowWindow(hwnd.0 as _, SW_HIDE);
        }
    }
}

/// 창을 띄우고 입력 포커스도 준다.
pub fn show_with_focus(window: &WebviewWindow) {
    let _ = window.unminimize();
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            ShowWindow(hwnd.0 as _, SW_SHOW);
        }
    }
    let _ = window.set_focus();
}

/// 화면을 띄울 수 없을 때 쓰는 기본 오류 창.
pub fn error_box(message: &str) {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (text, title) = (wide(message), wide("할 일 시간 알리미"));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}
