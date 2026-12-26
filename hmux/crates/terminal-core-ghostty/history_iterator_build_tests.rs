// The control plane's tests write their fixtures the same way.
#[path = "../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use super::build_history_iterator;
use crate::ghostty_proof_receipt::StagedArtifacts;
use fixture_executable::write_fixture_executable;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// Out of order, like the archive Zig's build system emits.
const COMPILER_MEMBERS: [&str; 5] = [
    "proof_answer.o",
    "proof_delta.o",
    "proof_charlie.o",
    "proof_bravo.o",
    "proof_alpha.o",
];

fn run(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn members(archive: &Path) -> Vec<String> {
    let output = Command::new("ar").arg("t").arg(archive).output().unwrap();
    assert!(output.status.success(), "list {}", archive.display());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|member| !member.starts_with("__.SYMDEF"))
        .map(str::to_string)
        .collect()
}

fn fixture(root: &Path, outcome: &str) -> StagedArtifacts {
    let source = root.join("input/source/src");
    let toolchain = root.join("input/toolchain/zig-fixture");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&toolchain).unwrap();
    fs::write(
        source.join("lib_vt.zig"),
        "const terminal = @import(\"terminal/main.zig\");\n",
    )
    .unwrap();
    let mut archive = Command::new("ar");
    archive.arg("rcs").arg(toolchain.join("fixture.a"));
    for (index, member) in COMPILER_MEMBERS.iter().enumerate() {
        let stem = member.trim_end_matches(".o");
        let source = root.join(format!("{stem}.c"));
        fs::write(
            &source,
            format!("int {stem}(void) {{ return {}; }}\n", 41 + index),
        )
        .unwrap();
        run(Command::new("cc")
            .arg("-c")
            .arg(&source)
            .arg("-o")
            .arg(root.join(member)));
        archive.arg(root.join(member));
    }
    run(&mut archive);
    run(Command::new("ar")
        .arg("rcs")
        .arg(toolchain.join("unreviewed.a"))
        .arg(root.join(COMPILER_MEMBERS[0])));
    // The compiler is a tiny stand-in whose `ar`/`ranlib` forward to the system
    // tools (minus `D`, which Apple's ar lacks, and the symbol table entry that
    // only Apple's listing shows). Archive extraction, the production build and
    // normalization, native archive, final linker and consumer execution are real.
    let zig = toolchain.join("zig");
    write_fixture_executable(
        &zig,
        format!(
            r#"#!/bin/sh
set -eu
case $1 in
  ar)
    operation=${{2%D}}
    shift 2
    if [ "$operation" = t ]; then
      listing=$(/usr/bin/ar t "$@")
      printf '%s\n' "$listing" | while IFS= read -r member; do
        case $member in __.SYMDEF*) ;; *) printf '%s\n' "$member" ;; esac
      done
      exit 0
    fi
    exec /usr/bin/ar "$operation" "$@" ;;
  ranlib)
    shift
    [ "$1" != -D ] || shift
    exec /usr/bin/ranlib "$@" ;;
esac
prefix=
while [ "$#" -gt 0 ]; do
  if [ "$1" = --prefix ]; then prefix=$2; shift; fi
  shift
done
[ -n "$prefix" ]
/bin/mkdir -p "$prefix/lib"
case {outcome} in
  success) /bin/cp "${{0%/*}}/fixture.a" "$prefix/lib/libhmux-ghostty-history-iterator.a" ;;
  failure) printf partial > "$prefix/lib/libhmux-ghostty-history-iterator.a"; exit 42 ;;
  missing) exit 0 ;;
  symlink) /bin/ln -s "${{0%/*}}/fixture.a" "$prefix/lib/libhmux-ghostty-history-iterator.a" ;;
  unreviewed) /bin/cp "${{0%/*}}/unreviewed.a" "$prefix/lib/libhmux-ghostty-history-iterator.a" ;;
esac
"#
        ),
    );
    let source_archive = root.join("source.tar.gz");
    run(Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&source_archive)
        .arg("-C")
        .arg(root.join("input"))
        .arg("source"));
    let zig_archive = root.join("zig.tar.xz");
    run(Command::new("/usr/bin/tar")
        .arg("-cJf")
        .arg(&zig_archive)
        .arg("-C")
        .arg(root.join("input/toolchain"))
        .arg("zig-fixture"));
    let uucode_archive = root.join("uucode.tar.gz");
    fs::write(&uucode_archive, b"fixture package").unwrap();
    let highway_archive = root.join("highway.tar.gz");
    fs::write(&highway_archive, b"fixture package").unwrap();
    StagedArtifacts {
        include_dir: source,
        library: toolchain.join("fixture.a"),
        library_name: "fixture".into(),
        history_iterator_library: None,
        history_iterator_library_name: None,
        source_archive,
        zig_archive,
        uucode_archive,
        highway_archive,
        watched_paths: Vec::new(),
    }
}

fn entries(root: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            result.extend(entries(&entry.path()));
        }
        result.push(entry.path());
    }
    result.sort();
    result
}

fn target() -> &'static str {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else {
            "x86_64-apple-darwin"
        }
    } else if cfg!(target_arch = "aarch64") {
        "aarch64-unknown-linux-musl"
    } else {
        "x86_64-unknown-linux-musl"
    }
}

#[test]
fn successful_build_retires_preparation_and_keeps_a_linkable_library() {
    let root = tempfile::tempdir().unwrap();
    let artifacts = fixture(root.path(), "success");
    let out = root.path().join("out");
    fs::create_dir(&out).unwrap();
    let other_output = out.join("unrelated-output");
    fs::write(&other_output, b"keep").unwrap();
    for _ in 0..2 {
        let library = build_history_iterator(&artifacts, target(), &out);
        let mut sorted = COMPILER_MEMBERS.map(str::to_string).to_vec();
        sorted.sort();
        assert_eq!(members(&library), sorted, "link the normalized archive");
        let mut expected = vec![library.clone(), other_output.clone()];
        expected.sort();
        assert_eq!(
            entries(&out),
            expected,
            "build preparation must not accumulate"
        );
        assert_eq!(fs::read(&other_output).unwrap(), b"keep");
        let consumer = root.path().join("consumer.c");
        let executable = root.path().join("consumer");
        fs::write(
            &consumer,
            "int proof_answer(void); int main(void) { return proof_answer() == 41 ? 0 : 1; }\n",
        )
        .unwrap();
        run(Command::new("cc")
            .arg(&consumer)
            .arg(&library)
            .arg("-o")
            .arg(&executable));
        run(&mut Command::new(&executable));
    }
}

#[test]
fn failed_compiler_or_unusable_library_retires_scratch_without_replacing_outputs() {
    for outcome in ["failure", "missing", "symlink", "unreviewed"] {
        let root = tempfile::tempdir().unwrap();
        let good = fixture(&root.path().join("good"), "success");
        let bad = fixture(&root.path().join("bad"), outcome);
        let out = root.path().join("out");
        fs::create_dir(&out).unwrap();
        let library = build_history_iterator(&good, target(), &out);
        let before = fs::read(&library).unwrap();
        let failed = std::panic::catch_unwind(|| build_history_iterator(&bad, target(), &out));
        assert!(failed.is_err(), "{outcome} must fail the build");
        assert_eq!(
            fs::read(&library).unwrap(),
            before,
            "retain previous archive"
        );
        assert_eq!(
            entries(&out),
            vec![library],
            "failed preparation must retire"
        );
    }
}
