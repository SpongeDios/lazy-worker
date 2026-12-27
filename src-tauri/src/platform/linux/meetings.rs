//! The Linux adapter of `MeetingSupport`. PipeWire gives the audio of another program on every desktop that this app
//! runs on, so only the processor can be in the way.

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
