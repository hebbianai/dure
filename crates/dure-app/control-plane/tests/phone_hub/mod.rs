#[path = "../../src/phone_hub/reconcile_wakes.rs"]
#[allow(
    dead_code,
    reason = "alerts tests exercise AlertOwner without the wake scheduler"
)]
pub(crate) mod reconcile_wakes;

// Keep each suite inside the module it exercises. This preserves private
// access and test names without pulling in the whole hub service.
#[allow(dead_code, reason = "the hub also drives the watch and chat passes")]
mod alerts {
    include!("../../src/phone_hub/alerts.rs");

    mod tests;
}

pub(crate) use home::HostLock;

#[allow(
    dead_code,
    reason = "the hub service also opens and retires identities"
)]
pub(crate) mod home {
    include!("../../src/phone_hub/home.rs");

    mod tests;
}

#[path = "../../src/phone_hub/kept_boxes.rs"]
#[allow(dead_code, reason = "only the file format is needed here")]
mod kept_boxes;

#[allow(dead_code, reason = "other hub tests also hold the disk")]
mod kept_file {
    include!("../../src/phone_hub/kept_file.rs");

    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt as _;

    mod tests;
}

#[allow(
    dead_code,
    reason = "notice delivery also formats summaries and chooses reserves"
)]
mod notices {
    include!("../../src/phone_hub/notices/admission.rs");

    mod tests;
}
