//! Where this copy of Dure came from, as far as the phone can tell (#1923).
//!
//! The update line sends a person where their next version comes from: the
//! App Store, or TestFlight for a build installed from there
//! (`mobile/src/appStore.ts`). The answer rides on [`crate::RuntimeInfo`].

use serde::Serialize;

/// [`install_source`]'s answer, in the words the screen reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InstallSource {
    #[serde(rename = "app_store")]
    AppStore,
    /// TestFlight, or Xcode: both install a build that carries a sandbox
    /// receipt, and the App Store never does.
    #[serde(rename = "testflight")]
    TestFlight,
    /// Not iOS: Android has no store listing, and the desktop shell this
    /// crate's tests run in has none to tell.
    #[serde(rename = "unknown")]
    Unknown,
}

/// Reads the bundle's receipt path. iOS deprecated it in favour of StoreKit's
/// Swift-only `AppTransaction`; it still answers, and the worst a wrong
/// answer does is send Update to the other Apple page.
#[must_use]
pub fn install_source() -> InstallSource {
    #[cfg(target_os = "ios")]
    {
        let sandbox = objc2_foundation::NSBundle::mainBundle()
            .appStoreReceiptURL()
            .and_then(|url| url.lastPathComponent())
            .is_some_and(|name| name.to_string() == "sandboxReceipt");
        if sandbox {
            InstallSource::TestFlight
        } else {
            InstallSource::AppStore
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        InstallSource::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_reads_the_source_in_its_own_words() {
        for (source, word) in [
            (InstallSource::AppStore, "app_store"),
            (InstallSource::TestFlight, "testflight"),
            (InstallSource::Unknown, "unknown"),
        ] {
            assert_eq!(serde_json::to_value(source).unwrap(), word);
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn only_ios_can_tell() {
        assert_eq!(install_source(), InstallSource::Unknown);
    }
}
