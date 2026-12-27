//! What a Dure program keeps of its own panic: where it was, always, and what
//! it said only when that is a text written in the program's source. A message
//! that was built while the program ran can carry data (#2570).

use std::panic::{Location, PanicHookInfo};
use std::path::{Component, Path};

/// What `panic` said, when that is a text written in the program's source.
/// Rust hands such a message over as a `&'static str`, and as a `String` once
/// anything was put into it. `expect` gives a `String` whatever its text, so
/// there the place has to do.
pub fn fixed_message(panic: &PanicHookInfo<'_>) -> Option<&'static str> {
    panic.payload().downcast_ref::<&'static str>().copied()
}

/// A place in the source as `file:line`, without the folder the program was
/// built in.
pub fn place(location: &Location<'_>) -> String {
    format!("{}:{}", source_file(location.file()), location.line())
}

/// A source file by its place in this repository, in a dependency or in the
/// standard library. The compiler knows many by their whole path, and the
/// folder a program was built in can name a person. A file from anywhere else
/// keeps its name alone.
fn source_file(path: &str) -> String {
    /// `hmux/crates/hmux-local-platform` is three folders deep in it.
    const THIS_CRATE: &str = env!("CARGO_MANIFEST_DIR");
    let path = Path::new(path);
    let repository = Path::new(THIS_CRATE).ancestors().nth(3);
    let within = match repository.and_then(|repository| path.strip_prefix(repository).ok()) {
        Some(within) => within,
        None => path,
    };
    let names: Vec<_> = within
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let after = |folders: &[&str], then: usize| {
        // The last one: a person's own folders can have the same names.
        let at = names.windows(folders.len()).rposition(|at| at == folders)?;
        names
            .get(at + folders.len() + then..)
            .filter(|rest| !rest.is_empty())
    };
    // Not `is_relative`: on Windows that is also a path without a drive.
    let known = if !within.has_root() {
        Some(&names[..])
    } else if path.starts_with("/rustc") {
        names.get(2..)
    } else {
        // `registry/src/<index>/<crate>`, `git/checkouts/<name>/<commit>` and
        // Rust's own sources, where they are installed.
        after(&["registry", "src"], 1)
            .or_else(|| after(&["git", "checkouts"], 2))
            .or_else(|| after(&["rustlib", "src", "rust"], 0))
    };
    known
        .unwrap_or_else(|| &names[names.len().saturating_sub(1)..])
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_leaves_out_the_folder_the_program_was_built_in() {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3);
        let here = |file: &str| repository.unwrap().join(file).display().to_string();
        for (path, kept) in [
            // A crate of this workspace, as Cargo names it to the compiler.
            ("control-plane/src/lib.rs", "control-plane/src/lib.rs"),
            // One outside it, and code generated into this repository.
            (&here("hmux/crates/a/src/b.rs"), "hmux/crates/a/src/b.rs"),
            (&here("target/out/gen.rs"), "target/out/gen.rs"),
            (
                "/home/jane/.cargo/registry/src/index-1/tokio-1.2.3/src/task.rs",
                "tokio-1.2.3/src/task.rs",
            ),
            (
                "/home/jane/.cargo/git/checkouts/fork-1/abc/src/lib.rs",
                "src/lib.rs",
            ),
            (
                "/rustc/abc/library/core/src/option.rs",
                "library/core/src/option.rs",
            ),
            (
                "/home/jane/.rustup/toolchains/1.97/lib/rustlib/src/rust/library/core/src/option.rs",
                "library/core/src/option.rs",
            ),
            (
                "/srv/registry/src/acme/jane/.cargo/registry/src/index-1/a-1.0.0/src/b.rs",
                "a-1.0.0/src/b.rs",
            ),
            // Anywhere else, such as a build folder of its own.
            ("/home/jane/src/dure-2/target/out/gen.rs", "gen.rs"),
            ("/home/jane/src/secret-project/src/lib.rs", "lib.rs"),
            ("/", ""),
        ] {
            assert_eq!(source_file(path), kept, "{path}");
        }
    }
}
