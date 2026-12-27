//! Whether this device can follow meetings.
//!
//! Meetings needs audio from another program (a Core Audio process tap on macOS) and the models that run on
//! the Apple silicon GPU, so only some devices support it. The section shows why when this device does not.

use serde::Serialize;

/// Why a device cannot follow meetings. The webview shows the word of each (`meetingsReason*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// The processor is not one the models run on.
    Processor,
    /// The system is older than the one that can give another program's audio.
    SystemVersion,
    /// No adapter exists for this system yet.
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Supported,
    Unsupported(Reason),
}

impl Support {
    pub fn is_supported(self) -> bool {
        self == Self::Supported
    }

    pub fn reason(self) -> Option<Reason> {
        match self {
            Self::Supported => None,
            Self::Unsupported(reason) => Some(reason),
        }
    }
}

pub trait MeetingSupport: Send + Sync {
    /// Whether this device can follow meetings now.
    fn support(&self) -> Support;
}

/// Whether the processor runs the helpers that run the models: outside the Mac they are built for AVX2 (x86-64-v3, since
/// 2013). See `build.rs`.
#[cfg(all(not(target_os = "macos"), target_arch = "x86_64"))]
pub fn fast_enough() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") && is_x86_feature_detected!("bmi2") && is_x86_feature_detected!("f16c")
}

#[cfg(all(not(target_os = "macos"), not(target_arch = "x86_64")))]
pub fn fast_enough() -> bool {
    true
}
