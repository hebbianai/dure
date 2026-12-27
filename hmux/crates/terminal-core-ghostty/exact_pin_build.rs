//! Exact-pin Zig build steps shared by the supply builder (`src/supply.rs`) and
//! the build script (`history_iterator_build.rs`). Every Zig-built static
//! archive passes through [`normalize_static_archive`] before a native linker
//! sees it.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::{Command, Stdio};

/// The pinned Zig 0.16.0 release for a Mac with Apple silicon, which builds
/// every proof. The Windows recipe always names it.
pub(crate) const MAC_ZIG_ARCHIVE_SHA256: &str =
    "b23d70deaa879b5c2d486ed3316f7eaa53e84acf6fc9cc747de152450d401489";
pub(crate) const MAC_ZIG_EXECUTABLE_SHA256: &str =
    "e6cd688d25664983833aae272f501d4bceeae304875b8f1741209d15fd13a4ec";

/// The pinned Zig 0.16.0 release for the host that runs this code. The supply
/// builder and the build script both execute it, so a Unix receipt names the
/// Zig of the host it was built on. `scripts/ensure-ghostty-vt-proof.mjs` pins
/// the same hashes to choose the download.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub(crate) const ZIG_ARCHIVE_SHA256: &str = MAC_ZIG_ARCHIVE_SHA256;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub(crate) const ZIG_EXECUTABLE_SHA256: &str = MAC_ZIG_EXECUTABLE_SHA256;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) const ZIG_ARCHIVE_SHA256: &str =
    "70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) const ZIG_EXECUTABLE_SHA256: &str =
    "2317bbb91798556d9d0f38aabdac23db83f0979b25f767259ae474546724087c";

pub(crate) fn hermetic_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("TZ", "UTC")
        .env("SOURCE_DATE_EPOCH", "0")
        .env("ZERO_AR_DATE", "1")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("http_proxy", "http://127.0.0.1:9")
        .env("https_proxy", "http://127.0.0.1:9")
        .env("all_proxy", "http://127.0.0.1:9")
        .env("NO_PROXY", "")
        .env("no_proxy", "");
    command
}

pub(crate) fn run_zig(
    zig: &Path,
    source: &Path,
    global_cache: &Path,
    local_cache: &Path,
    install: &Path,
    target: &str,
) -> Result<(), String> {
    let status = hermetic_command(zig)
        .current_dir(source)
        .arg("build")
        .arg("--global-cache-dir")
        .arg(global_cache)
        .arg("--cache-dir")
        .arg(local_cache)
        .arg("--prefix")
        .arg(install)
        .arg(format!("-Dtarget={target}"))
        .args([
            "-Demit-lib-vt=true",
            "-Demit-xcframework=false",
            "-Dsimd=true",
            "-Doptimize=ReleaseFast",
            "-Dstrip=true",
            "-Dversion-string=1.3.2-dev",
        ])
        .status()
        .map_err(|error| format!("launch exact-pin Zig: {error}"))?;
    if !status.success() {
        return Err(format!("exact-pin Zig build exited with {status}"));
    }
    Ok(())
}

pub(crate) fn expose_pinned_terminal_internals(source: &Path) -> Result<(), String> {
    let lib_vt = source.join("src/lib_vt.zig");
    let contents = fs::read_to_string(&lib_vt)
        .map_err(|error| format!("read exact-pin Zig module: {error}"))?;
    let declaration = "const terminal = @import(\"terminal/main.zig\");";
    if contents.matches(declaration).count() != 1 {
        return Err("exact-pin Zig module terminal declaration changed".into());
    }
    let exposed = contents.replacen(
        declaration,
        &format!(
            "{declaration}\n\n/// Hmux exact-pin leaf access; never exported on the product wire.\n\
             pub const hmux_c_api = terminal.c_api;\n\
             /// Native Page/snapshot access for the opaque cold archive.\n\
             pub const hmux_terminal = terminal;"
        ),
        1,
    );
    fs::write(&lib_vt, exposed)
        .map_err(|error| format!("install exact-pin Hmux internal seam: {error}"))
}

/// Rewrites `library` in place with the pinned `zig ar crsD` and `zig ranlib -D`.
/// The result has sorted members, zeroed metadata and the target's native
/// archive layout. Zig's build-system archiver does not pad Mach-O members to
/// 8 bytes, which newer Apple linkers reject; this archiver does.
pub(crate) fn normalize_static_archive(
    zig: &Path,
    library: &Path,
    build_root: &Path,
    object_extension: &str,
    member_count: usize,
    label: &str,
    objcopy: Option<&Path>,
) -> Result<(), String> {
    validate_file_shape(library)?;
    let members = archive_members(zig, library)?;
    let mut sorted = BTreeMap::<String, String>::new();
    for member in members {
        let basename = Path::new(&member)
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| format!("archive member does not have one UTF-8 basename: {member}"))?
            .to_string();
        if Path::new(&basename).extension() != Some(OsStr::new(object_extension)) {
            return Err(format!("archive member is not one object file: {member}"));
        }
        if sorted.insert(basename.clone(), member).is_some() {
            return Err(format!("archive has duplicate object basename {basename}"));
        }
    }
    if sorted.len() != member_count {
        return Err(format!(
            "archive has {} objects; reviewed normalizer requires {member_count}",
            sorted.len()
        ));
    }

    let extracted = build_root.join(format!("normalized-{label}-archive-members"));
    let raw = if objcopy.is_some() {
        fs::create_dir(&extracted)
            .map_err(|error| format!("create normalized archive member root: {error}"))?;
        build_root.join(format!("raw-{label}-archive-members"))
    } else {
        extracted.clone()
    };
    fs::create_dir(&raw).map_err(|error| format!("create raw archive member root: {error}"))?;
    for (basename, member) in &sorted {
        let raw_destination = raw.join(basename);
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&raw_destination)
            .map_err(|error| format!("create normalized object {basename}: {error}"))?;
        let status = hermetic_command(zig)
            .args(["ar", "p"])
            .arg(library)
            .arg(member)
            .stdout(Stdio::from(output))
            .status()
            .map_err(|error| format!("launch pinned Zig ar extraction for {basename}: {error}"))?;
        if !status.success() {
            return Err(format!(
                "pinned Zig ar extraction for {basename} exited with {status}"
            ));
        }
        validate_file_shape(&raw_destination)?;
        if let Some(objcopy) = objcopy {
            let destination = extracted.join(basename);
            // llvm-objcopy rewrites COFF symbol indices while stripping debug
            // data but does not rewrite the addrsig index table. The table is
            // only an optimization hint; keeping it would make the normalized
            // object invalid at the final LLD boundary.
            let status = hermetic_command(objcopy)
                .arg("--strip-debug")
                .arg("--remove-section=.llvm_addrsig")
                .arg(&raw_destination)
                .arg(&destination)
                .status()
                .map_err(|error| format!("launch pinned rust-objcopy for {basename}: {error}"))?;
            if !status.success() {
                return Err(format!(
                    "pinned rust-objcopy for {basename} exited with {status}"
                ));
            }
            validate_file_shape(&destination)?;
        }
    }

    let normalized = build_root.join(format!("{label}.normalized.archive"));
    if normalized.exists() {
        return Err(format!(
            "normalized archive destination already exists {}",
            normalized.display()
        ));
    }
    let mut create = hermetic_command(zig);
    create
        .current_dir(&extracted)
        .args(["ar", "crsD"])
        .arg(&normalized);
    for basename in sorted.keys() {
        create.arg(basename);
    }
    let status = create
        .status()
        .map_err(|error| format!("launch pinned Zig deterministic archiver: {error}"))?;
    if !status.success() {
        return Err(format!(
            "pinned Zig deterministic archiver exited with {status}"
        ));
    }
    let status = hermetic_command(zig)
        .args(["ranlib", "-D"])
        .arg(&normalized)
        .status()
        .map_err(|error| format!("launch pinned Zig deterministic ranlib: {error}"))?;
    if !status.success() {
        return Err(format!(
            "pinned Zig deterministic ranlib exited with {status}"
        ));
    }
    validate_file_shape(&normalized)?;

    let expected_names = sorted.keys().cloned().collect::<Vec<_>>();
    let normalized_names = archive_members(zig, &normalized)?;
    if normalized_names != expected_names {
        return Err("normalized archive member order or names changed".into());
    }
    for basename in &expected_names {
        let output = hermetic_command(zig)
            .args(["ar", "p"])
            .arg(&normalized)
            .arg(basename)
            .output()
            .map_err(|error| format!("re-read normalized object {basename}: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "re-read normalized object {basename} exited with {}",
                output.status
            ));
        }
        let extracted_object = fs::read(extracted.join(basename))
            .map_err(|error| format!("read normalized object {basename}: {error}"))?;
        if output.stdout != extracted_object {
            return Err(format!(
                "normalized archive object {basename} changed during repack"
            ));
        }
    }

    fs::copy(&normalized, library)
        .map_err(|error| format!("install normalized Ghostty archive: {error}"))?;
    if archive_members(zig, library)? != expected_names {
        return Err("installed Ghostty archive is not the normalized archive".into());
    }
    Ok(())
}

fn archive_members(zig: &Path, library: &Path) -> Result<Vec<String>, String> {
    let output = hermetic_command(zig)
        .args(["ar", "t"])
        .arg(library)
        .output()
        .map_err(|error| format!("launch pinned Zig archive listing: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "pinned Zig archive listing exited with {}",
            output.status
        ));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|error| format!("pinned Zig archive listing is not UTF-8: {error}"))?;
    let members = text.lines().map(str::to_string).collect::<Vec<_>>();
    if members.iter().any(|member| member.is_empty()) {
        return Err("pinned Zig archive listing contained an empty member".into());
    }
    Ok(members)
}

/// Rejects anything but one non-empty regular file, including symlinks.
pub(crate) fn validate_file_shape(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("inspect generated file {}: {error}", path.display()))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(format!(
            "generated path is not one non-empty regular file {}",
            path.display()
        ));
    }
    Ok(())
}
