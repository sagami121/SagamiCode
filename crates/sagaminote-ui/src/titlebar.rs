//! 独自タイトルバーのウィンドウドラッグ（Windows）。
//!
//! GPUI の start_window_move は Windows 未実装のため、
//! SagamiKyoshinView と同じく OS にキャプションドラッグとして渡す。
//! SendMessage は GPUI のイベント処理に再入してパニックするため使わない。

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTCAPTION, PostMessageW, WM_NCLBUTTONDOWN};

    thread_local! {
        static WINDOW_HWND: RefCell<Option<isize>> = const { RefCell::new(None) };
    }

    /// ウィンドウ生成直後に HWND を控える。
    pub fn register(window: &Window) {
        let hwnd = match <Window as HasWindowHandle>::window_handle(window)
            .ok()
            .map(|handle| handle.as_raw())
        {
            Some(RawWindowHandle::Win32(handle)) => Some(handle.hwnd.get()),
            _ => None,
        };
        if let Some(hwnd) = hwnd {
            WINDOW_HWND.with(|cell| *cell.borrow_mut() = Some(hwnd));
        }
    }

    /// タイトルバーのドラッグでウィンドウを移動する。
    pub fn start_drag() {
        WINDOW_HWND.with(|cell| {
            if let Some(hwnd) = *cell.borrow() {
                // SAFETY: register で控えた自ウィンドウの HWND に対して
                // キャプチャ解放と非クライアント領域クリックの投稿を行うだけ。
                unsafe {
                    ReleaseCapture();
                    PostMessageW(hwnd as HWND, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                }
            }
        });
    }
}

#[cfg(windows)]
pub use imp::{register, start_drag};

#[cfg(not(windows))]
pub fn register(_window: &gpui::Window) {}

#[cfg(not(windows))]
pub fn start_drag() {}
