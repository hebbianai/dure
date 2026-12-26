//! Saves a file on a server over SSH: whole or not at all, with the
//! permissions of the file it replaces, and through a link to the file the
//! link points to.
//!
//! The content waits beside the file in one of its own for each save, which
//! goes again whatever happens. A new file gets the account's normal
//! permissions.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;

use crate::files::quote_remote;
use crate::shell_words;

/// Bytes of the file for each command: base64 makes them 56,000 characters,
/// which leaves room for the rest of the script (`ssh::command`'s limit).
const PART: usize = 42_000;

/// A line each script prints as its last act.
const DONE: &str = "__DURE_REMOTE_SAVE_OK_V1__";
const PERMISSIONS_LOST: &str = "__DURE_REMOTE_SAVE_PERMISSIONS_V1__";

/// `exec` runs one command on the server and gives what it printed.
pub(crate) fn write_remote(
    exec: impl Fn(&str) -> Result<String, String>,
    path: &str,
    content: &str,
) -> Result<u64, String> {
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let save = SAVES.fetch_add(1, Ordering::Relaxed);
    // `file` is what is written: where a link leads, or the path itself.
    let start = format!(
        r#"file={path}
case $file in /*) ;; *) file=./$file ;; esac
links=0
while [ -L "$file" ]; do
  links=$((links + 1))
  [ "$links" -le 40 ]
  to=$(readlink "$file")
  case $to in /*) file=$to ;; *) file=${{file%/*}}/$to ;; esac
done
part=${{file%/*}}/.dure-save-{unique:x}-{process:x}-{save:x}
whole=$part.whole
"#,
        path = quote_remote(path),
        unique = now.as_nanos(),
        process = std::process::id(),
    );
    let run = |script: String| -> Result<(), String> {
        let script = format!("set -eu\n{start}{script}\necho {DONE}");
        let printed = exec(&format!("sh -c {}", shell_words::quote(&script)))?;
        let said = |word: &str| printed.lines().any(|line| line.trim() == word);
        if said(DONE) {
            Ok(())
        } else if said(PERMISSIONS_LOST) {
            Err("The remote file was not saved: its permissions could not be kept".into())
        } else {
            Err("Could not save the remote file".into())
        }
    };

    let bytes = content.as_bytes();
    let encode = |part: &[u8]| base64::engine::general_purpose::STANDARD.encode(part);
    let (first, rest) = bytes.split_at(bytes.len().min(PART));
    let saved = (|| {
        run(format!(
            r#"[ ! -d "$file" ]
umask 077
set -C
printf '%s' '{}' | base64 -d > "$part""#,
            encode(first)
        ))?;
        for part in rest.chunks(PART) {
            run(format!(
                r#"[ -f "$part" ]
printf '%s' '{}' | base64 -d >> "$part""#,
                encode(part)
            ))?;
        }
        run(finish(bytes.len()))
    })();
    if saved.is_err() {
        let _ = run(r#"rm -f "$part" "$whole""#.into());
    }
    saved.map(|()| bytes.len() as u64)
}

/// Gives the content its place. An existing file is first copied with all that
/// `cp -p` keeps, and the copy then gets the new content. `cp` can't read some
/// files a person may still save, and a write clears the set-ID bits, so the
/// mode is then set again as `ls` shows it. A set-ID bit belongs to its owner:
/// where the owner can't be kept, neither can the bit. A drive that knows no
/// permissions refuses to set them, so only the comparison decides.
fn finish(size: usize) -> String {
    format!(
        r#"trap 'rm -f "$part" "$whole"' EXIT
trap 'exit 1' HUP INT TERM
[ "$(wc -c < "$part")" -eq {size} ]
if [ -e "$file" ]; then
  mode() {{ ls -ld "$1" | cut -c1-10; }}
  owner() {{ ls -ldn "$1" | awk '{{ print $3, $4 }}'; }}
  kept=$(mode "$file")
  bits() {{ echo "$kept" | cut -c"$1" | sed 's/-//g; s/s/xs/; s/S/s/; s/t/x/; s/T//'; }}
  bits=u=$(bits 2-4),g=$(bits 5-7),o=$(bits 8-10)
  (umask 077; set -C; : > "$whole")
  cp -p "$file" "$whole" || :
  chmod u+rw "$whole" || :
  cat "$part" > "$whole"
  if [ "$(owner "$whole")" != "$(owner "$file")" ]; then
    bits=$(echo "$bits" | tr -d s)
  fi
  chmod "$bits" "$whole" || :
  if [ "$(mode "$whole")" != "$kept" ]; then
    echo {PERMISSIONS_LOST}
    exit 1
  fi
  mv -f "$whole" "$file"
else
  chmod =rw "$part" || :
  mv -f "$part" "$file"
fi"#
    )
}

/// The real commands, run by this computer's own shell and tools.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;
    use std::process::Command;

    fn sh(home: &Path, command: &str) -> Result<String, String> {
        let output = Command::new("sh")
            .args(["-c", &format!("umask 022\n{command}")])
            .env("HOME", home)
            .current_dir(home)
            .output()
            .map_err(|error| error.to_string())?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn save(home: &Path, path: &Path, content: &str) -> Result<u64, String> {
        write_remote(|command| sh(home, command), path.to_str().unwrap(), content)
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    fn existing(folder: &Path, name: &str, mode: u32) -> std::path::PathBuf {
        let path = folder.join(name);
        std::fs::write(&path, "before, and longer than what comes after").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// More than two parts, with every kind of character a shell reads.
    fn long() -> String {
        "a 'quoted' \"line\" with $HOME, `date`, \\ and 두레\r\n".repeat(2_500)
    }

    #[test]
    fn a_saved_file_keeps_its_permissions() {
        for wanted in [
            0o600, 0o644, 0o755, 0o444, 0o640, 0o200, 0o000, 0o2775, 0o2755, 0o2664, 0o4755,
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = existing(root.path(), "it's a file.txt", wanted);
            assert_eq!(mode(&path), wanted, "{wanted:o}");
            assert_eq!(save(root.path(), &path, "after\n"), Ok(6), "{wanted:o}");
            assert_eq!(mode(&path), wanted, "{wanted:o}");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "after\n");
            assert_eq!(names(root.path()), ["it's a file.txt"]);
        }
    }

    #[test]
    fn a_long_file_arrives_whole_and_an_empty_one_too() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        for content in [long(), String::new()] {
            assert_eq!(save(root.path(), &path, &content), Ok(content.len() as u64));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }
    }

    #[test]
    fn a_new_file_gets_the_normal_permissions() {
        let root = tempfile::tempdir().unwrap();
        write_remote(|command| sh(root.path(), command), "~/new file", "hi").unwrap();
        let path = root.path().join("new file");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hi");
        assert_eq!(mode(&path), 0o644);
        assert_eq!(names(root.path()), ["new file"]);
    }

    #[test]
    fn a_link_stays_and_the_file_it_points_to_is_saved() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("real");
        std::fs::create_dir(&folder).unwrap();
        let target = existing(&folder, "file", 0o600);
        symlink("real/file", root.path().join("near")).unwrap();
        symlink(root.path().join("near"), root.path().join("far")).unwrap();
        symlink("real/fresh", root.path().join("dangling")).unwrap();
        for (link, content) in [("near", "one"), ("far", "two")] {
            save(root.path(), &root.path().join(link), content).unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), content);
        }
        save(root.path(), &root.path().join("dangling"), "three").unwrap();
        for link in ["near", "far", "dangling"] {
            assert!(root.path().join(link).is_symlink(), "{link}");
        }
        assert_eq!(
            std::fs::read_to_string(folder.join("fresh")).unwrap(),
            "three"
        );
        assert_eq!(mode(&target), 0o600);
        assert_eq!(names(&folder), ["file", "fresh"]);

        symlink("loop", root.path().join("loop")).unwrap();
        assert!(save(root.path(), &root.path().join("loop"), "x").is_err());
    }

    #[test]
    fn the_parts_wait_in_a_file_of_the_account_alone() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o644);
        let seen = Cell::new(0);
        write_remote(
            |command| {
                let printed = sh(root.path(), command);
                for name in names(root.path()) {
                    if name != "a" {
                        assert_eq!(mode(&root.path().join(name)), 0o600);
                        seen.set(seen.get() + 1);
                    }
                }
                printed
            },
            path.to_str().unwrap(),
            &long(),
        )
        .unwrap();
        assert!(seen.get() >= 2);
    }

    #[test]
    fn a_failure_after_the_first_part_leaves_only_the_file_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        let before = std::fs::read_to_string(&path).unwrap();
        // The second command never reaches the server, then its last one fails.
        for failing in [1, 3] {
            let count = Cell::new(0);
            let saved = write_remote(
                |command| {
                    let turn = count.replace(count.get() + 1);
                    if turn == failing {
                        return Err("connection lost".into());
                    }
                    sh(root.path(), command)
                },
                path.to_str().unwrap(),
                &long(),
            );
            assert_eq!(saved, Err("connection lost".into()));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
            assert_eq!(names(root.path()), ["a"]);
        }
    }

    #[test]
    fn two_saves_at_once_each_put_a_whole_file_there() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        let first = Cell::new(true);
        write_remote(
            |command| {
                let printed = sh(root.path(), command);
                if first.replace(false) {
                    save(root.path(), &path, &"other ".repeat(20_000)).unwrap();
                    assert_eq!(
                        std::fs::read_to_string(&path).unwrap(),
                        "other ".repeat(20_000)
                    );
                }
                printed
            },
            path.to_str().unwrap(),
            &long(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), long());
        assert_eq!(names(root.path()), ["a"]);
    }

    #[test]
    fn a_file_whose_permissions_cannot_be_kept_stays_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o644);
        let before = std::fs::read_to_string(&path).unwrap();
        // A server where neither tool sets permissions.
        for (name, script) in [("cp", "cat \"$2\" > \"$3\""), ("chmod", ":")] {
            let tool = tools.path().join(name);
            std::fs::write(&tool, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let saved = write_remote(
            |command| {
                let path = shell_words::quote(tools.path().to_str().unwrap());
                sh(
                    root.path(),
                    &format!("PATH={path}:$PATH\nexport PATH\n{command}"),
                )
            },
            path.to_str().unwrap(),
            "after",
        );
        assert!(saved.unwrap_err().contains("permissions"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(names(root.path()), ["a"]);
    }

    #[test]
    fn a_folder_or_a_place_that_is_not_there_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("folder")).unwrap();
        assert!(save(root.path(), &root.path().join("folder"), "x").is_err());
        assert!(save(root.path(), &root.path().join("missing/a"), "x").is_err());
        assert_eq!(names(root.path()), ["folder"]);
    }
}
