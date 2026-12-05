//! The phone hub, hosted by this backend (#1246).
//!
//! The hub itself is `dure-phone-hub`. This backend hosts it only when it
//! advertises [`HOST_CAPABILITY`]: until then the desktop app keeps hosting
//! it, as before.

mod home;

/// Advertised when this backend hosts the phone hub.
pub(crate) const HOST_CAPABILITY: &str = "phone_hub.host.v1";
