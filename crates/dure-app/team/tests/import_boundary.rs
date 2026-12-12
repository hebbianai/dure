//! The core stays pure: no async runtime, storage, transport, UI shell or
//! session runtime, in its manifest or its sources.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

/// Crates the core may depend on. Anything else is an adapter's business.
const ALLOWED_DEPENDENCIES: &[&str] = &["serde", "serde_json", "sha2", "unicode-security"];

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
    let mut for_tests = false;
    let mut found = Vec::new();

    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            // Build and dev dependencies would ship or run with the core too.
            in_dependencies = line.contains("dependencies");
            for_tests = line == "[dev-dependencies]";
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
        // The tests run against the core itself, with its roles in memory.
        let itself = for_tests && name == CORE;
        assert!(
            itself || ALLOWED_DEPENDENCIES.contains(&name.as_str()),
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

/// How packages turn the roles in memory on for what they ship, as Cargo
/// reads their manifests: each a line that says who does, and how. The host
/// among those roles counts its ids, so only tests may have them.
fn shipped_in_memory(packages: &[Value]) -> Vec<String> {
    let mut shipped = Vec::new();
    for package in packages {
        let name = text(&package["name"]);
        let mut core = Vec::new();
        if name == CORE {
            core.push(String::new());
        }
        for dependency in list(&package["dependencies"]) {
            if text(&dependency["name"]) != CORE {
                continue;
            }
            // A dependency can go by another name in its manifest.
            let called = dependency["rename"].as_str().unwrap_or(CORE);
            core.extend([format!("{called}/"), format!("{called}?/")]);
            let asks = list(&dependency["features"]).iter().any(|on| on == MEMORY);
            if asks && dependency["kind"] != "dev" {
                shipped.push(format!("{name} depends on {CORE} with {MEMORY}"));
            }
        }
        // A feature can turn it on too: one of the core's own, or one of
        // whatever depends on it.
        for (feature, turns_on) in package["features"].as_object().into_iter().flatten() {
            let reaches = |on: &Value| core.iter().any(|core| *on == format!("{core}{MEMORY}"));
            if list(turns_on).iter().any(reaches) {
                shipped.push(format!("{name} has it on with its feature {feature}"));
            }
        }
    }
    shipped
}

const CORE: &str = env!("CARGO_PKG_NAME");
const MEMORY: &str = "memory";

fn text(value: &Value) -> &str {
    value.as_str().expect("a text")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

/// Every manifest below `directory` that names the core.
fn manifests_naming_the_core(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read a directory") {
        let entry = entry.expect("read an entry");
        let name = entry.file_name().into_string().unwrap_or_default();
        let is_directory = entry.file_type().expect("its type").is_dir();
        if is_directory && !name.starts_with('.') && name != "target" && name != "node_modules" {
            manifests_naming_the_core(&entry.path(), found);
        } else if name == "Cargo.toml" {
            let body = fs::read_to_string(entry.path()).expect("read a manifest");
            if body.contains(CORE) {
                found.push(entry.path());
            }
        }
    }
}

#[test]
fn no_crate_ships_the_roles_in_memory() {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut manifests = Vec::new();
    manifests_naming_the_core(&repository, &mut manifests);

    let mut for_tests = 0;
    for manifest in manifests {
        // Cargo says what it reads in a manifest, however that is written.
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let read = Command::new(cargo)
            .args([
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--offline",
            ])
            .arg("--manifest-path")
            .arg(&manifest)
            .output()
            .expect("run cargo");
        let said = String::from_utf8_lossy(&read.stderr);
        assert!(read.status.success(), "{}: {said}", manifest.display());
        let read: Value = serde_json::from_slice(&read.stdout).expect("what cargo says parses");
        let packages = list(&read["packages"]);
        assert_eq!(
            shipped_in_memory(packages),
            Vec::<String>::new(),
            "{}",
            manifest.display()
        );
        let dependencies = packages.iter().flat_map(|of| list(&of["dependencies"]));
        for_tests += dependencies
            .filter(|on| on["name"] == CORE && list(&on["features"]).iter().any(|on| on == MEMORY))
            .count();
    }
    assert!(for_tests > 0, "the manifests that use them were read");
}

#[test]
fn every_way_to_ship_the_roles_in_memory_is_seen() {
    let package = |name: &str, dependencies: Value, features: Value| {
        [json!({"name": name, "dependencies": dependencies, "features": features})]
    };
    let on = |kind: Value, rename: Value, features: Value| json!([{"name": CORE, "kind": kind, "rename": rename, "features": features}]);
    let null = || Value::Null;
    let plain = || on(null(), null(), json!([]));
    let ships = [
        package("app", on(null(), null(), json!(["memory"])), json!({})),
        package(
            "app",
            on(json!("build"), null(), json!(["memory"])),
            json!({}),
        ),
        package(
            "app",
            on(null(), json!("core"), json!(["memory"])),
            json!({}),
        ),
        package("app", plain(), json!({"default": ["dure-team/memory"]})),
        package("app", plain(), json!({"qa": ["dure-team?/memory"]})),
        package(
            "app",
            on(null(), json!("core"), json!([])),
            json!({"qa": ["core/memory"]}),
        ),
        package(
            CORE,
            json!([]),
            json!({"memory": [], "default": ["memory"]}),
        ),
    ];
    for package in ships {
        assert_eq!(shipped_in_memory(&package).len(), 1, "{package:?}");
    }
    let for_tests = [
        package(
            "app",
            on(json!("dev"), null(), json!(["memory"])),
            json!({}),
        ),
        package("app", plain(), json!({"default": ["other/memory"]})),
        package(
            "app",
            json!([]),
            json!({"default": ["memory"], "memory": []}),
        ),
        package(CORE, json!([]), json!({"memory": []})),
    ];
    for package in for_tests {
        assert_eq!(shipped_in_memory(&package), Vec::<String>::new());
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
