//! The Windows adapter of `UserVerification`: Windows Hello (face, fingerprint or PIN), and the password of the account
//! where nobody set Hello up.
//!
//! The password goes to Windows as its own dialog packed it, and only a sign-in of this same user counts. The app never
//! reads it.

use super::{
    frames,
    identity::{this_user_sid, user_of_token, Handle},
};
use crate::platform::{Code, UserVerification, VERIFY_DENIED, VERIFY_UNAVAILABLE};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{Arc, Once, OnceLock},
    thread,
};
use windows::{
    core::{factory, HSTRING},
    Security::Credentials::UI::{UserConsentVerificationResult as Answer, UserConsentVerifier, UserConsentVerifierAvailability as Availability},
    Win32::{Foundation::HWND as Window, System::WinRT::IUserConsentVerifierInterop},
};
use windows_future::IAsyncOperation;
use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_LOGON_FAILURE, ERROR_SUCCESS, HWND, LPARAM, NTSTATUS},
        Security::{
            Authentication::Identity::{LsaConnectUntrusted, LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser, LSA_STRING, SECURITY_LOGON_TYPE},
            Credentials::{CredUIPromptForWindowsCredentialsW, CREDUIWIN_ENUMERATE_CURRENT_USER, CREDUI_INFOW},
            TOKEN_SOURCE,
        },
        System::{Com::CoTaskMemFree, Threading::GetCurrentProcessId},
        UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible},
    },
};

/// How many wrong passwords the dialog takes before the answer is no. Opening again asks again.
const TRIES: usize = 3;
/// `STATUS_LOGON_FAILURE` and `STATUS_ACCOUNT_RESTRICTION`, which `windows-sys` does not have.
const WRONG_PASSWORD: NTSTATUS = 0xC000_006D_u32 as i32;
const NO_PASSWORD: NTSTATUS = 0xC000_006E_u32 as i32;

pub fn adapter() -> Arc<dyn UserVerification> {
    Arc::new(Hello)
}

struct Hello;

impl UserVerification for Hello {
    fn verify(&self, reason: &str) -> Result<(), Code> {
        let window = own_window();
        match hello(window, reason) {
            Some(answer) => answer,
            None => password(window, reason),
        }
    }

    /// Windows answers through a service, so the first answer is no and a thread looks.
    fn biometrics(&self) -> bool {
        static OFFERED: OnceLock<bool> = OnceLock::new();
        static LOOK: Once = Once::new();
        LOOK.call_once(|| {
            thread::spawn(|| OFFERED.set(offered()));
        });
        OFFERED.get().copied().unwrap_or(false)
    }
}

/// Whether this person set Windows Hello up on this device.
fn offered() -> bool {
    UserConsentVerifier::CheckAvailabilityAsync().and_then(|asked| asked.join()).is_ok_and(|now| now == Availability::Available)
}

/// The window of this app that the question goes over: the one in front, or any that shows. Without one, the one in front
/// of all, so the question never opens behind it.
fn own_window() -> HWND {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        if process != GetCurrentProcessId() || IsWindowVisible(window) == 0 {
            return 1;
        }
        *(found as *mut HWND) = window;
        0
    }
    // SAFETY: the callback runs during the call, so what it fills outlives it.
    unsafe {
        let mut found: HWND = null_mut();
        if frames::front_of_others().is_some() {
            EnumWindows(Some(look), (&raw mut found) as LPARAM);
        }
        if found.is_null() { GetForegroundWindow() } else { found }
    }
}

/// Asks with Windows Hello. `None` when it cannot ask here, so the password does.
fn hello(window: HWND, reason: &str) -> Option<Result<(), Code>> {
    if !offered() {
        return None;
    }
    let asked = factory::<UserConsentVerifier, IUserConsentVerifierInterop>().and_then(|verifier| {
        // SAFETY: the window is only a place for the question, and the call checks it.
        let question: IAsyncOperation<Answer> = unsafe { verifier.RequestVerificationForWindowAsync(Window(window), &HSTRING::from(reason)) }?;
        question.join()
    });
    asked.map_or(None, meaning)
}

/// What an answer of Windows Hello says. `None` when it did not get to ask.
fn meaning(answer: Answer) -> Option<Result<(), Code>> {
    match answer {
        Answer::Verified => Some(Ok(())),
        Answer::DeviceNotPresent | Answer::NotConfiguredForUser | Answer::DisabledByPolicy | Answer::DeviceBusy => None,
        _ => Some(Err(VERIFY_DENIED)),
    }
}

/// What the dialog packed. It holds the password, so it is cleared before it is freed.
struct Packed {
    data: *mut c_void,
    length: u32,
}

impl Drop for Packed {
    fn drop(&mut self) {
        if self.data.is_null() {
            return;
        }
        // SAFETY: the dialog gave a buffer of this length, which this value owns and frees once. A volatile write is not
        // left out by the compiler, although nothing reads the buffer again.
        unsafe {
            for at in 0..self.length as usize {
                self.data.cast::<u8>().add(at).write_volatile(0);
            }
            CoTaskMemFree(self.data);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Asks for the password of the account in the dialog of Windows.
fn password(window: HWND, reason: &str) -> Result<(), Code> {
    let (title, words) = (wide(crate::meetings::floating::TITLE), wide(reason));
    let about = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        hwndParent: window,
        pszMessageText: words.as_ptr(),
        pszCaptionText: title.as_ptr(),
        hbmBanner: null_mut(),
    };
    let mut wrong = ERROR_SUCCESS;
    for _ in 0..TRIES {
        let (mut package, mut packed) = (0, Packed { data: null_mut(), length: 0 });
        // SAFETY: the texts and the out values outlive the call.
        let answer = unsafe {
            CredUIPromptForWindowsCredentialsW(&about, wrong, &mut package, null(), 0, &mut packed.data, &mut packed.length, null_mut(), CREDUIWIN_ENUMERATE_CURRENT_USER)
        };
        match answer {
            ERROR_SUCCESS => {}
            ERROR_CANCELLED => return Err(VERIFY_DENIED),
            _ => return Err(VERIFY_UNAVAILABLE),
        }
        match sign_in(package, &packed) {
            // Another person who has an account here does not open what is of this one.
            Ok(token) => return user_of_token(&token).is_ok_and(|user| user == this_user_sid()).then_some(()).ok_or(VERIFY_DENIED),
            Err(status) => refused(status)?,
        }
        wrong = ERROR_LOGON_FAILURE;
    }
    Err(VERIFY_DENIED)
}

/// What a sign-in that failed means. `Ok` when the person may try again.
fn refused(status: NTSTATUS) -> Result<(), Code> {
    match status {
        WRONG_PASSWORD => Ok(()),
        // Windows signs nobody in from an app to an account without a password, so there is nothing to ask for.
        NO_PASSWORD => Err(VERIFY_UNAVAILABLE),
        _ => Err(VERIFY_DENIED),
    }
}

/// Signs in with what the dialog packed, only to know whose it is: the token closes with its scope.
fn sign_in(package: u32, packed: &Packed) -> Result<Handle, NTSTATUS> {
    let mut name = *b"LazyWork";
    let origin = LSA_STRING { Length: name.len() as u16, MaximumLength: name.len() as u16, Buffer: name.as_mut_ptr() };
    let source = TOKEN_SOURCE { SourceName: name.map(|letter| letter as _), ..Default::default() };
    let (mut lsa, mut token) = (null_mut(), null_mut());
    let (mut profile, mut length, mut session, mut quotas, mut detail) = (null_mut(), 0, Default::default(), Default::default(), 0);
    // SAFETY: every pointer is to a value that outlives the calls, and each thing that Windows gives is freed once.
    unsafe {
        let connected = LsaConnectUntrusted(&mut lsa);
        if connected < 0 {
            return Err(connected);
        }
        let status = LsaLogonUser(
            lsa, &origin, SECURITY_LOGON_TYPE::Interactive, package, packed.data, packed.length, null(), &source, &mut profile, &mut length, &mut session, &mut token, &mut quotas,
            &mut detail,
        );
        LsaDeregisterLogonProcess(lsa);
        if !profile.is_null() {
            LsaFreeReturnBuffer(profile);
        }
        if status < 0 { Err(status) } else { Ok(Handle(token)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_yes_of_hello_opens_and_a_hello_that_cannot_ask_leaves_it_to_the_password() {
        assert_eq!(meaning(Answer::Verified), Some(Ok(())));
        for no in [Answer::Canceled, Answer::RetriesExhausted, Answer(99)] {
            assert_eq!(meaning(no), Some(Err(VERIFY_DENIED)), "{no:?}");
        }
        for absent in [Answer::DeviceNotPresent, Answer::NotConfiguredForUser, Answer::DisabledByPolicy, Answer::DeviceBusy] {
            assert_eq!(meaning(absent), None, "{absent:?}");
        }
    }

    #[test]
    fn a_wrong_password_asks_again_and_an_account_without_one_cannot_ask() {
        assert_eq!(refused(WRONG_PASSWORD), Ok(()));
        assert_eq!(refused(NO_PASSWORD), Err(VERIFY_UNAVAILABLE));
        assert_eq!(refused(-1), Err(VERIFY_DENIED));
    }

    #[test]
    fn a_sign_in_with_nothing_is_refused() {
        assert!(sign_in(0, &Packed { data: null_mut(), length: 0 }).is_err());
    }

    /// It asks the person at the device: `cargo test hello_asks -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn hello_asks_the_person() {
        println!("Windows Hello is set up: {}", offered());
        println!("{:?}", adapter().verify("Open your meetings"));
    }

    /// The same for the dialog that asks where Windows Hello cannot: `cargo test password_asks -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn password_asks_the_person() {
        println!("{:?}", password(own_window(), "Open your meetings"));
    }
}
