//! Saves a file on a server over SSH: whole or not at all, with the
//! permissions of the file it replaces, and through a link to the file the
//! link points to.
//!
//! One command does it. It reads the script and then the content from its
//! input, so neither depends on how the account's login shell quotes. The
//! content waits beside the file in one of its own for each save, which goes
//! again whatever happens.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::files::quote_remote;

/// What the script prints as its last act.
const DONE: &str = "__DURE_REMOTE_SAVE_OK_V1__";
const PERMISSIONS_LOST: &str = "__DURE_REMOTE_SAVE_PERMISSIONS_V1__";

/// `exec` runs one command on the server, gives it the bytes to read and gives
/// back what it printed.
pub(crate) fn write_remote(
    exec: impl FnOnce(&str, &[u8]) -> Result<String, String>,
    path: &str,
    content: &str,
) -> Result<u64, String> {
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let unique = format!(
        "{:x}-{:x}-{:x}",
        now.as_nanos(),
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    );
    let script = script(path, &unique, content.len());
    // A shell may read ahead on its own input; `dd` takes the script and no
    // byte of the content. Where a login shell's startup files took some of
    // it, or not all of it arrives, this is not the script, and nothing runs.
    let command = format!(
        r#"sh -c 's=$(dd bs=1 count={} 2>/dev/null); case $s in "save()"*"save {unique}") eval "$s";; esac'"#,
        script.len()
    );
    let printed = exec(&command, &[script.as_bytes(), content.as_bytes()].concat())?;
    let said = |word: &str| printed.lines().any(|line| line.trim() == word);
    if said(DONE) {
        Ok(content.len() as u64)
    } else if said(PERMISSIONS_LOST) {
        Err("The remote file was not saved: its permissions could not be kept".into())
    } else {
        Err("Could not save the remote file".into())
    }
}

/// A function and, at the end, the call that shows the whole of it is there.
///
/// An existing file is first copied with all that `cp -p` keeps, and the copy
/// then gets the new content, readable to the account alone until it is whole.
/// `cp` can't read some files a person may still save, and a write clears the
/// set-ID bits, so the mode is then set again as `ls` shows it. A set-ID bit
/// belongs to its owner: where the owner can't be kept, neither can the bit. A
/// drive that knows no permissions refuses to set them, so only the comparison
/// decides. A new file gets the account's normal permissions.
fn script(path: &str, unique: &str, size: usize) -> String {
    format!(
        r#"save() {{
set -eu
file={path}
case $file in /*) ;; *) file=./$file ;; esac
links=0
while [ -L "$file" ]; do
  links=$((links + 1))
  [ "$links" -le 40 ]
  to=$(readlink "$file")
  case $to in /*) file=$to ;; *) file=${{file%/*}}/$to ;; esac
done
[ ! -d "$file" ]
part=${{file%/*}}/.dure-save-{unique}
trap 'rm -f "$part"' EXIT
trap 'exit 1' HUP INT PIPE TERM
(umask 077; set -C; : > "$part")
mode() {{ ls -ld "$1" | cut -c1-10; }}
owner() {{ ls -ldn "$1" | awk '{{ print $3, $4 }}'; }}
kept=
if [ -e "$file" ]; then
  kept=$(mode "$file")
  cp -p "$file" "$part" || :
  # A locked file on a Mac gives its copy the lock, which nothing could remove.
  chflags nouchg "$part" 2>/dev/null || :
  chmod u+rw,go= "$part" || :
fi
cat > "$part"
[ "$(wc -c < "$part")" -eq {size} ]
if [ -n "$kept" ]; then
  bits() {{ echo "$kept" | cut -c"$1" | sed 's/-//g; s/s/xs/; s/S/s/; s/t/x/; s/T//'; }}
  bits=u=$(bits 2-4),g=$(bits 5-7),o=$(bits 8-10)
  if [ "$(owner "$part")" != "$(owner "$file")" ]; then
    bits=$(echo "$bits" | tr -d s)
  fi
  chmod "$bits" "$part" || :
  if [ "$(mode "$part")" != "$kept" ]; then
    echo {PERMISSIONS_LOST}
    exit 1
  fi
else
  chmod =rw "$part" || :
fi
mv -f "$part" "$file"
echo {DONE}
}}
save {unique}"#,
        path = quote_remote(path),
    )
}

/// The real commands, run by this computer's own shell and tools.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::shell_words;
    use std::io::Write;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Runs `command` as a server does: as the one argument of the account's
    /// login shell, with `input` in a pipe.
    fn login(shell: &str, home: &Path, command: &str, input: &[u8]) -> Result<String, String> {
        let mut child = Command::new("sh")
            .args(["-c", "umask 022; exec \"$0\" -c \"$1\"", shell, command])
            .env("HOME", home)
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let input = input.to_vec();
        // A command may end without reading it all.
        let feeding = std::thread::spawn(move || drop(stdin.write_all(&input)));
        let output = child.wait_with_output().unwrap();
        feeding.join().unwrap();
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn sh(home: &Path, command: &str, input: &[u8]) -> Result<String, String> {
        login("sh", home, command, input)
    }

    fn save(home: &Path, path: &Path, content: &str) -> Result<u64, String> {
        let exec = |command: &str, input: &[u8]| sh(home, command, input);
        write_remote(exec, path.to_str().unwrap(), content)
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

    /// More than a pipe holds, with every kind of character a shell reads.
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
        let exec = |command: &str, input: &[u8]| sh(root.path(), command, input);
        write_remote(exec, "~/new file", "hi").unwrap();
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
    fn every_login_shell_saves() {
        let mut ran = Vec::new();
        for shell in ["sh", "bash", "dash", "zsh", "ksh", "csh", "tcsh", "fish"] {
            let there = Command::new(shell).args(["-c", "exit 0"]).output();
            if there.is_err() {
                continue;
            }
            let root = tempfile::tempdir().unwrap();
            let path = existing(root.path(), "it's a $file! \\ `x`", 0o640);
            let exec = |command: &str, input: &[u8]| login(shell, root.path(), command, input);
            let saved = write_remote(exec, path.to_str().unwrap(), &long());
            assert_eq!(saved, Ok(long().len() as u64), "{shell}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), long(), "{shell}");
            assert_eq!(mode(&path), 0o640, "{shell}");
            ran.push(shell);
        }
        println!("login shells: {ran:?}");
    }

    #[test]
    fn the_command_carries_no_content_and_the_waiting_file_is_the_accounts_alone() {
        for kept in [Some(0o644), None] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("a");
            if let Some(kept) = kept {
                existing(root.path(), "a", kept);
            }
            let content = "a word of the file";
            let exec = |command: &str, input: &[u8]| {
                assert!(!command.contains("word"), "{command}");
                assert!(
                    command.len() < 200 && !command.contains(['\n', '!']),
                    "{command}"
                );
                // Everything but the last byte has arrived: look, then send it.
                let mut child = Command::new("sh")
                    .args(["-c", &format!("umask 022; {command}")])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut stdin = child.stdin.take().unwrap();
                let (last, most) = input.split_last().unwrap();
                stdin.write_all(most).unwrap();
                let deadline = Instant::now() + Duration::from_secs(30);
                let waiting = loop {
                    assert!(
                        Instant::now() < deadline,
                        "no waiting file with the content"
                    );
                    let mut names = names(root.path()).into_iter();
                    let part = names.find(|name| name.starts_with(".dure-save-"));
                    let part = part.map(|name| root.path().join(name));
                    match part {
                        Some(part)
                            if std::fs::read(&part)
                                .is_ok_and(|had| had == most[most.len() - content.len() + 1..]) =>
                        {
                            break part;
                        }
                        _ => std::thread::sleep(Duration::from_millis(10)),
                    }
                };
                assert_eq!(mode(&waiting), 0o600);
                stdin.write_all(&[*last]).unwrap();
                drop(stdin);
                let output = child.wait_with_output().unwrap();
                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            };
            write_remote(exec, path.to_str().unwrap(), content).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
            assert_eq!(mode(&path), 0o644);
            assert_eq!(names(root.path()), ["a"]);
        }
    }

    #[test]
    fn a_save_cut_off_anywhere_leaves_only_the_file_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        let before = std::fs::read_to_string(&path).unwrap();
        let content = long();
        let script = script(path.to_str().unwrap(), "1-2-3", content.len()).len();
        // In the script, right before the content, and in the content.
        for arrived in [
            0,
            script / 2,
            script - 2,
            script - 1,
            script,
            script + 60_000,
        ] {
            let exec = |command: &str, input: &[u8]| sh(root.path(), command, &input[..arrived]);
            let saved = write_remote(exec, path.to_str().unwrap(), &content);
            assert!(saved.is_err(), "{arrived}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "{arrived}");
            assert_eq!(names(root.path()), ["a"], "{arrived}");
        }
    }

    #[test]
    fn a_failed_connection_says_so() {
        let saved = write_remote(|_, _| Err("connection lost".into()), "/a", "x");
        assert_eq!(saved, Err("connection lost".into()));
    }

    #[test]
    fn nothing_of_the_file_runs_where_a_startup_file_reads_the_input() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        let before = std::fs::read_to_string(&path).unwrap();
        for taken in [1, 9, 40, 5_000] {
            let exec = |command: &str, input: &[u8]| {
                let startup = format!("dd bs=1 count={taken} >/dev/null 2>&1; {command}");
                sh(root.path(), &startup, input)
            };
            let content = "\ntouch ran\n".repeat(1_000);
            assert!(write_remote(exec, path.to_str().unwrap(), &content).is_err());
            assert_eq!(names(root.path()), ["a"], "{taken}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        }
    }

    #[test]
    fn two_saves_at_once_each_put_a_whole_file_there() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o600);
        let other = "other ".repeat(20_000);
        // The other save starts and ends while this one has sent half.
        let exec = |command: &str, input: &[u8]| {
            let (first, rest) = input.split_at(input.len() / 2);
            let mut child = Command::new("sh")
                .args(["-c", command])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(first).unwrap();
            save(root.path(), &path, &other).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), other);
            stdin.write_all(rest).unwrap();
            drop(stdin);
            let output = child.wait_with_output().unwrap();
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        write_remote(exec, path.to_str().unwrap(), &long()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), long());
        assert_eq!(names(root.path()), ["a"]);
    }

    /// A Mac's "Locked" file: the save is refused and leaves nothing.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_locked_file_stays_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let path = existing(root.path(), "a", 0o644);
        let flag = |flag: &str| {
            let done = Command::new("chflags").arg(flag).arg(&path).status();
            assert!(done.unwrap().success());
        };
        flag("uchg");
        let saved = save(root.path(), &path, "after");
        flag("nouchg");
        assert!(saved.is_err());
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
        let exec = |command: &str, input: &[u8]| {
            let path = shell_words::quote(tools.path().to_str().unwrap());
            let command = format!("PATH={path}:$PATH; export PATH; {command}");
            sh(root.path(), &command, input)
        };
        let saved = write_remote(exec, path.to_str().unwrap(), "after");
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
