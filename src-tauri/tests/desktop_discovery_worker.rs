#![cfg(unix)]

#[path = "../src/hmux/discovery_worker.rs"]
mod paired_worker;

#[test]
fn missing_or_symlinked_bundled_reader_is_not_replaced_by_an_independent_install() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("dure");
    std::fs::write(&executable, "owned desktop path fixture").unwrap();
    assert!(paired_worker::resolve(&executable)
        .unwrap_err()
        .contains("bundled reader"));
    let real_worker =
        paired_worker::resolve(std::path::Path::new(env!("CARGO_BIN_EXE_dure"))).unwrap();
    symlink(real_worker, root.path().join("hmux-runtime")).unwrap();
    assert!(paired_worker::resolve(&executable)
        .unwrap_err()
        .contains("bundled reader"));
}
