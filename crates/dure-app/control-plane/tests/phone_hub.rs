#[path = "support/backend_log.rs"]
mod support;
use support::*;

// Compile just the alert owner and the files it uses. Keep the tests inside
// their modules so they can exercise the private state under the same names.
mod phone_hub {
    #[allow(dead_code, reason = "the hub also drives the watch and chat passes")]
    mod alerts {
        include!("../src/phone_hub/alerts.rs");

        mod tests;
    }

    #[path = "../../src/phone_hub/kept_boxes.rs"]
    #[allow(dead_code, reason = "only the file format is needed here")]
    mod kept_boxes;

    #[allow(dead_code, reason = "other hub tests also hold the disk")]
    mod kept_file {
        include!("../src/phone_hub/kept_file.rs");

        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        mod tests;
    }
}
