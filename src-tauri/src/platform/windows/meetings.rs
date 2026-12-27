//! The Windows adapter of `MeetingSupport`. Windows 11 gives the audio of another program and the picture of its window, so
//! only the processor can be in the way.

use crate::platform::{meetings::fast_enough, MeetingSupport, Reason, Support};
use std::sync::Arc;

pub fn adapter() -> Arc<dyn MeetingSupport> {
    Arc::new(Desktop)
}

struct Desktop;

impl MeetingSupport for Desktop {
    fn support(&self) -> Support {
        if fast_enough() {
            Support::Supported
        } else {
            Support::Unsupported(Reason::Processor)
        }
    }
}
