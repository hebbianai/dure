//! The core stays pure: no async runtime, storage, transport, UI shell or
//! session runtime, in its manifest or its sources.

use std::fs;
use std::path::{Path, PathBuf};

/// Crates the core may depend on. Anything else is an adapter's business.
const ALLOWED_DEPENDENCIES: &[&str] = &["serde", "serde_json", "sha2"];

const FORBIDDEN_SOURCE_REFERENCES: &[&str] = &[
    "tokio",
    "futures",
    "sqlx",
    "rusqlite",
    "rustls",
    "ring::",
    "tauri",
    "hmux",
    "std::fs",
    "std::net",
    "std::process",
    "std::env",
    "std::thread",
    "std::time::SystemTime",
    "std::time::Instant",
    "dure_app",
    "dure_hub",
    "dure_relay",
    "dure_phone",
];

/// Whether `source` names `forbidden`: anywhere but in the middle of a longer
/// word, so `String::new` is not a use of `ring::` and `tokio_rustls` is one of
/// `rustls`.
fn reaches_for(source: &str, forbidden: &str) -> bool {
    source.match_indices(forbidden).any(|(at, _)| {
        !source[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphabetic)
    })
}

fn rust_sources(directory: &Path, sources: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read a source directory") {
        let path = entry.expect("read a source entry").path();
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

#[test]
fn the_manifest_names_only_the_allowed_dependencies() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    let mut in_dependencies = false;
    let mut found = Vec::new();

    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            // Build and dev dependencies would ship or run with the core too.
            in_dependencies = line.contains("dependencies");
            continue;
        }
        if !in_dependencies || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line
            .split(['=', ' ', '.'])
            .next()
            .expect("a dependency name")
            .to_string();
        assert!(
            ALLOWED_DEPENDENCIES.contains(&name.as_str()),
            "{name} is not a dependency the core may take"
        );
        found.push(name);
    }
    assert!(!found.is_empty(), "the manifest's dependencies were read");
}

#[test]
fn the_sources_reach_for_no_runtime_storage_or_transport() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rust_sources(&root.join("src"), &mut sources);
    assert!(!sources.is_empty());

    for source in sources {
        let body = fs::read_to_string(&source).expect("read a source file");
        for forbidden in FORBIDDEN_SOURCE_REFERENCES {
            assert!(
                !reaches_for(&body, forbidden),
                "{} reaches for {forbidden}",
                source.display()
            );
        }
    }
}

#[test]
fn a_forbidden_name_is_found_wherever_a_word_of_it_begins() {
    for reach in [
        "use ring::signature;",
        "::ring::rand",
        "(ring::digest",
        "x_ring::y",
    ] {
        assert!(reaches_for(reach, "ring::"), "{reach}");
    }
    assert!(reaches_for("use tokio_rustls::TlsStream;", "rustls"));
    assert!(!reaches_for("String::new()", "ring::"));
    assert!(reaches_for("String::new(); ring::rand", "ring::"));
}
