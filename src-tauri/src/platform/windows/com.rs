//! COM and WinRT in a thread of this app.

use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// COM in this thread, for as long as the value lives.
pub struct Com(bool);

impl Com {
    pub fn start() -> Self {
        // SAFETY: the thread is new, and what it starts here ends with the value.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: it pairs with the call that answered yes.
            unsafe { CoUninitialize() };
        }
    }
}
