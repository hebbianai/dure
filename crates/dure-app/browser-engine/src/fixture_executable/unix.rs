use std::path::{Path, PathBuf};

#[path = "../../../control-plane/src/fixture_executable.rs"]
mod fixture;
pub(crate) use fixture::write_fixture_executable;

pub(crate) fn marker_script(marker: &Path) -> PathBuf {
    let path = marker.with_file_name("chromium-fixture");
    write_fixture_executable(
        &path,
        format!(
            "#!/bin/sh\nprintf spawned > '{}'\nexit 1\n",
            marker.display()
        ),
    );
    path
}
