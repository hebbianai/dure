use std::io::Write;
use std::path::{Path, PathBuf};

// Only the inactive-admission tests use a Windows command script. The tests
// that need a running Unix shell still compile but cannot launch here.
pub(crate) fn write_fixture_executable(path: impl AsRef<Path>, script: impl AsRef<[u8]>) {
    dure_private_files::create_private_file(path.as_ref())
        .unwrap()
        .write_all(script.as_ref())
        .unwrap();
}

pub(crate) fn marker_script(marker: &Path) -> PathBuf {
    let path = marker.with_file_name("chromium-fixture.cmd");
    write_fixture_executable(
        &path,
        format!("@echo spawned > \"{}\"\r\nexit /b 1\r\n", marker.display()),
    );
    path
}
