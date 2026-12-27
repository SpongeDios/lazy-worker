//! Keeps the keyboard out of the windows that float over the work of the person. A web page takes it on a click, even in a
//! window with `WS_EX_NOACTIVATE`, so such a window gives it back at once to the one that had it. The click still arrives.

use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::{
        atomic::{AtomicPtr, Ordering},
        Mutex, MutexGuard, PoisonError,
    },
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT},
    },
};

static HOOK: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
/// The last window in front that is not one of ours here.
static OWNER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static WINDOWS: Mutex<Quiet> = Mutex::new(Quiet(Vec::new()));

/// The windows that stay out of the keyboard, each with whether the person writes in it now.
struct Quiet(Vec<(usize, bool)>);

/// What a window that came to the front means.
#[derive(Debug, PartialEq, Eq)]
enum Front {
    /// Another window: the keyboard goes back to it later.
    Owner,
    /// A window that floats and must give the keyboard back.
    GivesBack,
    /// A window that floats, where the person writes.
    Writes,
}

impl Quiet {
    /// Adds a window, or says of one that is here whether the person writes in it.
    fn set(&mut self, window: HWND, writes: bool) {
        match self.0.iter_mut().find(|(known, _)| *known == window as usize) {
            Some(known) => known.1 = writes,
            None => self.0.push((window as usize, writes)),
        }
    }

    fn remove(&mut self, window: HWND) {
        self.0.retain(|(known, _)| *known != window as usize);
    }

    /// Another window has the keyboard, so nobody writes in these any more, also when a page did not notice.
    fn stop_writing(&mut self) {
        self.0.iter_mut().for_each(|(_, writes)| *writes = false);
    }

    fn meaning(&self, window: HWND) -> Front {
        match self.0.iter().find(|(known, _)| *known == window as usize) {
            None => Front::Owner,
            Some((_, true)) => Front::Writes,
            Some((_, false)) => Front::GivesBack,
        }
    }
}

fn windows() -> MutexGuard<'static, Quiet> {
    WINDOWS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives the keyboard back when `window` has it, or when no window does: it is on its way from one to another.
fn give_back(window: HWND) {
    let owner = OWNER.load(Ordering::Relaxed);
    // SAFETY: the calls take plain values. An owner that is gone only makes its call fail.
    unsafe {
        let front = GetForegroundWindow();
        if !owner.is_null() && (front == window || front.is_null()) {
            SetForegroundWindow(owner);
        }
    }
}

unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, window: HWND, _: i32, _: i32, _: u32, _: u32) {
    // The answer comes first, so no lock is held while Windows moves the keyboard.
    let meaning = windows().meaning(window);
    match meaning {
        Front::Owner => {
            OWNER.store(window, Ordering::Relaxed);
            // An event that waited says nothing of who writes now.
            // SAFETY: the call takes nothing.
            if unsafe { GetForegroundWindow() } == window {
                windows().stop_writing();
            }
        }
        // The event waits in a queue, so another window may be in front by now, which `give_back` looks at.
        Front::GivesBack => give_back(window),
        Front::Writes => {}
    }
}

/// Keeps the keyboard out of `window`. Call it on the thread that runs the event loop, which is where Windows calls back.
pub fn keep_out(window: HWND) {
    let mut windows = windows();
    windows.set(window, false);
    // SAFETY: the calls take plain values, and the procedure lives as long as the program.
    unsafe {
        let front = GetForegroundWindow();
        if windows.meaning(front) == Front::Owner {
            OWNER.store(front, Ordering::Relaxed);
        }
        if HOOK.load(Ordering::Relaxed).is_null() {
            HOOK.store(SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(on_front), 0, 0, WINEVENT_OUTOFCONTEXT), Ordering::Relaxed);
        }
    }
}

/// Gives the keyboard to a window of `keep_out` while the person writes in it, or takes it back to the window that had it.
/// False when Windows does not let it have the keyboard.
pub fn write_in(window: HWND, writes: bool) -> bool {
    windows().set(window, writes);
    if writes {
        // SAFETY: the calls take plain values. Windows allows it to the app that got the last press.
        unsafe { SetForegroundWindow(window) != 0 || GetForegroundWindow() == window }
    } else {
        give_back(window);
        true
    }
}

/// Forgets a window before it closes. The last one ends the watch. Call it on the thread of `keep_out`.
pub fn let_go(window: HWND) {
    let mut windows = windows();
    windows.remove(window);
    if windows.0.is_empty() {
        let hook = HOOK.swap(null_mut(), Ordering::Relaxed);
        if !hook.is_null() {
            // SAFETY: the hook came from `SetWinEventHook` on this same thread, and only the one that swaps it out ends it.
            unsafe { UnhookWinEvent(hook) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_floating_window_where_nobody_writes_gives_the_keyboard_back() {
        let [call, panel, menu] = [1usize, 2, 3].map(|number| number as HWND);
        let mut quiet = Quiet(Vec::new());
        quiet.set(panel, false);
        quiet.set(menu, true);
        assert_eq!([call, panel, menu].map(|window| quiet.meaning(window)), [Front::Owner, Front::GivesBack, Front::Writes]);
        quiet.set(panel, true);
        quiet.set(menu, false);
        assert_eq!([call, panel, menu].map(|window| quiet.meaning(window)), [Front::Owner, Front::Writes, Front::GivesBack]);
        quiet.stop_writing();
        assert_eq!([panel, menu].map(|window| quiet.meaning(window)), [Front::GivesBack, Front::GivesBack]);
        quiet.remove(menu);
        assert_eq!(quiet.meaning(menu), Front::Owner);
        assert_eq!(quiet.0.len(), 1, "a window that is set twice is one window");
    }
}
