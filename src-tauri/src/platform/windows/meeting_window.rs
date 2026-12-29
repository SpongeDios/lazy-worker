//! The Windows adapter of `FloatingWindow`. All calls run on the thread that owns windows.
//!
//! The window stands above the ones of other apps, out of the taskbar and of Alt+Tab, and has the keyboard only while the
//! person writes in it (`quiet_windows`). The page draws its background and its round corners.

use super::{frames, launcher_window::dress_floating, quiet_windows};
use crate::platform::{Code, FloatingWindow, Frame, Look, Native};
use std::{
    ptr::null_mut,
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GetSystemMetrics, IsWindowVisible, SetWindowPos, ShowWindow, HWND_TOPMOST, SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_SHOWWINDOW, SW_HIDE,
        },
    },
};

const FAILED: Code = "windowFailed";

/// Runs `run` with the native window of `window`, on the thread that owns windows. The web view takes the focus by itself
/// when its window gets it, so there is no pointer to it.
pub fn with_native(window: &tauri::WebviewWindow, run: impl FnOnce(Native) + Send + 'static) -> Result<(), Code> {
    let own = window.clone();
    window
        .run_on_main_thread(move || {
            if let Ok(handle) = own.hwnd() {
                run(Native { window: handle.0, view: null_mut() });
            }
        })
        .map_err(|_| FAILED)
}

pub fn adapter() -> Arc<dyn FloatingWindow> {
    Arc::new(Floating)
}

struct Floating;

/// Whether the main button of the pointer is down, which is the right one for a person who swapped them.
fn main_button_down() -> bool {
    // SAFETY: the calls take plain values.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        // The high bit says that it is down now.
        GetAsyncKeyState(i32::from(button)) < 0
    }
}

fn visible(window: HWND) -> bool {
    // SAFETY: the call takes a plain value.
    unsafe { IsWindowVisible(window) != 0 }
}

impl FloatingWindow for Floating {
    fn float(&self, native: Native) -> Result<Look, Code> {
        dress_floating(native.window, false);
        quiet_windows::keep_out(native.window);
        Ok(Look::Plain)
    }

    fn present(&self, native: Native, visible: bool) -> Result<(), Code> {
        // SAFETY: the caller has a live window.
        unsafe {
            if visible {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                return (SetWindowPos(native.window, HWND_TOPMOST, 0, 0, 0, 0, flags) != 0).then_some(()).ok_or(FAILED);
            }
            // The keyboard goes back before the window does: only the process in front may hand it over.
            quiet_windows::write_in(native.window, false);
            ShowWindow(native.window, SW_HIDE);
        }
        Ok(())
    }

    fn edit_notes(&self, native: Native, editing: bool) -> Result<(), Code> {
        if editing && !visible(native.window) {
            return Err(FAILED);
        }
        if quiet_windows::write_in(native.window, editing) {
            return Ok(());
        }
        quiet_windows::write_in(native.window, false);
        Err(FAILED)
    }

    fn reshape(&self, native: Native, frame: Frame, done: Box<dyn FnOnce() + Send>) -> Result<(), Code> {
        frames::reshape(native.window, &frame).then_some(()).ok_or(FAILED)?;
        done();
        Ok(())
    }

    fn dragging(&self) -> bool {
        main_button_down()
    }

    fn restore(&self, native: Native) -> Result<(), Code> {
        quiet_windows::write_in(native.window, false);
        quiet_windows::let_go(native.window);
        Ok(())
    }
}
