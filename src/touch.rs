//! 터치스크린 도우미. 손가락 입력 자체는 `patches/gpui_windows`가 GPUI에 넘긴다.
//!
//! - 마지막 입력이 터치였는지에 따라 단추를 크게 한다.
//! - Windows 터치 키보드를 띄운다.

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::Window;
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        },
        UI::WindowsAndMessaging::GetDesktopWindow,
    },
    core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, interface},
};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 화면을 그릴 때마다 부른다. 마지막 입력이 터치였는지를 기억한다.
pub fn update(window: &Window) {
    ACTIVE.store(window.last_input_was_touch(), Ordering::Relaxed);
}

/// 마지막 입력이 터치였는지.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// 단추 높이와 터치 대상의 최소 크기.
pub fn target() -> f32 {
    if active() { 40. } else { 28. }
}

#[interface("37c994e7-432b-4834-a2f7-dce1f13b834b")]
unsafe trait ITipInvocation: IUnknown {
    unsafe fn Toggle(&self, window: HWND) -> HRESULT;
}

/// 터치 키보드를 보이거나 숨긴다.
pub fn toggle_keyboard() -> Result<(), String> {
    // Windows가 터치 키보드를 내주는 COM 서버(UIHostNoLaunch).
    const SERVER: GUID = GUID::from_u128(0x4ce576fa_83dc_4f88_951c_9d0782b4e376);
    // SAFETY: COM을 이 스레드에서 쓰도록 초기화하고, 얻은 인터페이스는 이 함수 안에서만 쓴다.
    unsafe {
        // 이미 초기화되어 있어도(S_FALSE 등) 상관없다.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let tip: ITipInvocation = CoCreateInstance(&SERVER, None, CLSCTX_LOCAL_SERVER)
            .map_err(|e| format!("터치 키보드를 열 수 없습니다: {}", e.message()))?;
        tip.Toggle(GetDesktopWindow())
            .ok()
            .map_err(|e| format!("터치 키보드를 열 수 없습니다: {}", e.message()))
    }
}

#[cfg(test)]
mod tests {
    use windows::core::Interface;

    use super::*;

    #[test]
    fn targets_grow_for_touch() {
        ACTIVE.store(false, Ordering::Relaxed);
        assert_eq!(target(), 28.);
        ACTIVE.store(true, Ordering::Relaxed);
        assert_eq!(target(), 40.);
        ACTIVE.store(false, Ordering::Relaxed);
    }

    #[test]
    fn keyboard_interface_has_the_documented_id() {
        assert_eq!(
            ITipInvocation::IID,
            GUID::from_u128(0x37c994e7_432b_4834_a2f7_dce1f13b834b)
        );
    }
}
