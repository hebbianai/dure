use crate::exact_pin_build::{
    expose_pinned_terminal_internals, hermetic_command, normalize_static_archive, run_zig,
};
use crate::ghostty_proof_receipt;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const UUCODE_PACKAGE: &str = "uucode-0.2.0-ZZjBPlK5VADj7fdoq7G8LIHzD5o6FSkcBXXrRWr4jnrA.tar.gz";
const HIGHWAY_PACKAGE: &str = "N-V-__8AAGmZhABbsPJLfbqrh6JTHsXhY6qCaLAQyx25e0XE.tar.gz";
const ARCHIVE_MEMBER_COUNT: usize = 5;

pub(crate) fn build_history_iterator(
    artifacts: &ghostty_proof_receipt::StagedArtifacts,
    target: &str,
    out_dir: &Path,
) -> PathBuf {
    let zig_target = match target {
        "aarch64-apple-darwin" => "aarch64-macos",
        "x86_64-apple-darwin" => "x86_64-macos",
        "aarch64-unknown-linux-musl" => "aarch64-linux-musl",
        "x86_64-unknown-linux-musl" => "x86_64-linux-musl",
        other => panic!("unsupported exact-pin Hmux iterator target {other}"),
    };
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let iterator_source = manifest.join("src/ghostty_history_iterator.zig");
    let build_source = manifest.join("src/ghostty_history_iterator_build.zig");
    println!("cargo:rerun-if-changed={}", iterator_source.display());
    println!("cargo:rerun-if-changed={}", build_source.display());

    // Cargo owns OUT_DIR and build exclusion. Only this invocation owns scratch;
    // retain the link input separately so retries cannot delete an earlier one.
    let scratch = tempfile::Builder::new()
        .prefix("hmux-ghostty-history-iterator-")
        .suffix(".noindex")
        .tempdir_in(out_dir)
        .unwrap_or_else(|error| panic!("create owned iterator preparation: {error}"));
    let root = scratch.path();
    let install = root.join("install");
    let library = install.join("lib/libhmux-ghostty-history-iterator.a");
    let source = root.join("source");
    let global_cache = root.join("zig-global-cache");
    let local_cache = root.join("zig-local-cache");
    fs::create_dir_all(&source)
        .and_then(|_| fs::create_dir_all(global_cache.join("p")))
        .and_then(|_| fs::create_dir_all(&local_cache))
        .and_then(|_| fs::create_dir_all(&install))
        .unwrap_or_else(|error| panic!("create generated iterator build roots: {error}"));

    let extract = hermetic_command("/usr/bin/tar")
        .args(["-xzf"])
        .arg(&artifacts.source_archive)
        .args(["-C"])
        .arg(&source)
        .arg("--strip-components=1")
        .status()
        .unwrap_or_else(|error| panic!("launch exact-pin source extraction: {error}"));
    if !extract.success() {
        panic!("exact-pin source extraction exited with {extract}");
    }
    fs::copy(&build_source, source.join("build.zig"))
        .unwrap_or_else(|error| panic!("install Hmux iterator build overlay: {error}"));
    fs::copy(&iterator_source, source.join("hmux_history_iterator.zig"))
        .unwrap_or_else(|error| panic!("install Hmux iterator source: {error}"));
    expose_pinned_terminal_internals(&source).unwrap_or_else(|error| panic!("{error}"));
    fs::copy(
        &artifacts.uucode_archive,
        global_cache.join("p").join(UUCODE_PACKAGE),
    )
    .unwrap_or_else(|error| panic!("stage exact-pin uucode package: {error}"));
    if let Some(highway) = artifacts.highway_archive.as_ref() {
        fs::copy(highway, global_cache.join("p").join(HIGHWAY_PACKAGE))
            .unwrap_or_else(|error| panic!("stage exact-pin highway package: {error}"));
    }

    let zig_toolchain = root.join("zig-toolchain");
    fs::create_dir(&zig_toolchain)
        .unwrap_or_else(|error| panic!("create exact-pin Zig toolchain root: {error}"));
    let extract_zig = hermetic_command("/usr/bin/tar")
        .args(["-xJf"])
        .arg(&artifacts.zig_archive)
        .args(["-C"])
        .arg(&zig_toolchain)
        .status()
        .unwrap_or_else(|error| panic!("launch exact-pin Zig extraction: {error}"));
    if !extract_zig.success() {
        panic!("exact-pin Zig extraction exited with {extract_zig}");
    }
    let mut zig_roots = fs::read_dir(&zig_toolchain)
        .unwrap_or_else(|error| panic!("read exact-pin Zig root: {error}"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| panic!("read exact-pin Zig entry: {error}"));
    if zig_roots.len() != 1 {
        panic!("exact-pin Zig archive must contain one root");
    }
    let zig = zig_roots.pop().unwrap().path().join("zig");

    run_zig(
        &zig,
        &source,
        &global_cache,
        &local_cache,
        &install,
        zig_target,
    )
    .unwrap_or_else(|error| panic!("exact-pin Hmux iterator build: {error}"));
    normalize_static_archive(
        &zig,
        &library,
        root,
        "o",
        ARCHIVE_MEMBER_COUNT,
        "ghostty-history-iterator",
        None,
    )
    .unwrap_or_else(|error| panic!("normalize exact-pin Hmux iterator archive: {error}"));
    let retained = out_dir.join("libhmux-ghostty-history-iterator.a");
    fs::rename(&library, &retained)
        .unwrap_or_else(|error| panic!("retain completed iterator archive: {error}"));
    scratch
        .close()
        .unwrap_or_else(|error| panic!("retire iterator preparation: {error}"));
    retained
}

#[cfg(all(test, unix))]
#[path = "history_iterator_build_tests.rs"]
mod tests;
