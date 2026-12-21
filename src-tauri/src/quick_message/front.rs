//! macOS: the app the quick message box came forward over. A window that
//! hides there leaves its own app in front, so the person's next keys would
//! go to a Dure window; this app gets the front back instead.

use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};

/// An app that is not this one.
pub(super) struct OtherApp(Retained<NSRunningApplication>);

/// The app in front now, unless it is this one.
pub(super) fn other_app() -> Option<OtherApp> {
    // A press is read off the main thread, where no pool is in place.
    autoreleasepool(|_| {
        let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        (i64::from(front.processIdentifier()) != i64::from(std::process::id()))
            .then(|| OtherApp(front))
    })
}

impl OtherApp {
    /// Asks the system to bring it forward. This app is in front when it
    /// asks, which is when macOS lets one app hand the front to another; an
    /// app that has quit stays gone.
    pub(super) fn come_forward(&self) {
        self.0
            .activateWithOptions(NSApplicationActivationOptions::empty());
    }
}
