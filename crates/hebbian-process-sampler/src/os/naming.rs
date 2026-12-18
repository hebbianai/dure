//! Which processes name something: in the program they run, their working
//! folder, their arguments or their environment.

use std::collections::BTreeMap;
use std::io;

/// For each of `names`, the live processes of this machine that name it, as a
/// folder a program runs from or a path on an agent's `PATH` does. A name no
/// process holds is left out.
///
/// An error means the answer is unknown: the process table, or something a
/// process shows this user, could not be read. What the kernel hides from this
/// user is not an error: another user's environment, and the program of a
/// process that hides itself (`sshd`'s per-login process, Codex). Their
/// arguments are read where the kernel shows them.
#[cfg(target_os = "linux")]
pub fn processes_naming(names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    let mut naming = BTreeMap::<String, Vec<u32>>::new();
    for pid in super::listing::pids()? {
        let shown = linux::shown(pid)?;
        for name in names {
            if shown.iter().any(|bytes| contains(bytes, name.as_bytes())) {
                naming.entry(name.clone()).or_default().push(pid);
            }
        }
    }
    Ok(naming)
}

#[cfg(not(target_os = "linux"))]
pub fn processes_naming(_names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "which processes name a path can only be read on Linux",
    ))
}

#[cfg(target_os = "linux")]
fn contains(bytes: &[u8], name: &[u8]) -> bool {
    !name.is_empty() && bytes.windows(name.len()).any(|window| window == name)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, File};
    use std::io::{self, Read as _};
    use std::os::unix::ffi::OsStringExt as _;

    /// More than the kernel lets a program start with.
    const MAX_SHOWN_BYTES: u64 = 16 * 1024 * 1024;

    /// What the kernel shows of one process: its program and working folder,
    /// its arguments and its environment.
    pub(super) fn shown(pid: u32) -> io::Result<Vec<Vec<u8>>> {
        let mut shown = Vec::with_capacity(4);
        for link in ["exe", "cwd"] {
            let target = fs::read_link(format!("/proc/{pid}/{link}"));
            shown.extend(readable(pid, link, target)?.map(|path| path.into_os_string().into_vec()));
        }
        for file in ["cmdline", "environ"] {
            let contents = read(&format!("/proc/{pid}/{file}"));
            shown.extend(readable(pid, file, contents)?);
        }
        Ok(shown)
    }

    fn read(path: &str) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_SHOWN_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SHOWN_BYTES {
            return Err(io::Error::other("it is too large to read"));
        }
        Ok(bytes)
    }

    /// `None` for what a process that exited, a kernel thread or a process
    /// hidden from this user does not show.
    fn readable<T>(pid: u32, what: &str, read: io::Result<T>) -> io::Result<Option<T>> {
        match read {
            Ok(value) => Ok(Some(value)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                Ok(None)
            }
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("cannot read {what} of process {pid}: {error}"),
            )),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn name(label: &str) -> String {
        format!("0.2.1+{label}-{}", std::process::id())
    }

    /// Starts `command`. A program just copied is busy while a process another
    /// test is starting still holds the descriptor that wrote it.
    fn sleeping(command: &mut Command) -> Running {
        loop {
            match command.spawn() {
                Ok(child) => return Running(child),
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                    std::thread::yield_now();
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn naming(names: &[&String]) -> BTreeMap<String, Vec<u32>> {
        let names: Vec<String> = names.iter().map(|name| (*name).clone()).collect();
        processes_naming(&names).unwrap()
    }

    #[test]
    fn a_process_names_what_it_runs_where_it_works_and_what_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let (program, cwd, argument, variable, nobody) = (
            name("program"),
            name("cwd"),
            name("argument"),
            name("variable"),
            name("nobody"),
        );
        for directory in [&program, &cwd] {
            std::fs::create_dir(folder.path().join(directory)).unwrap();
        }
        let copied = folder.path().join(&program).join("sleep");
        std::fs::copy("/bin/sleep", &copied).unwrap();
        // Started by a name that says nothing, so only the program it runs does.
        let alias = folder.path().join("alias");
        std::os::unix::fs::symlink(&copied, &alias).unwrap();

        let runs_it = sleeping(Command::new(&alias).arg("60"));
        let works_there = sleeping(
            Command::new("sleep")
                .arg("60")
                .current_dir(folder.path().join(&cwd)),
        );
        // A shell waiting on its input, which shows the argument as given.
        let given_it = sleeping(
            Command::new("sh")
                .args([
                    "-c",
                    "read -r line; :",
                    &format!("/install/versions/{argument}/bin/dure.mjs"),
                ])
                .stdin(Stdio::piped()),
        );
        let on_its_path = sleeping(Command::new("sleep").arg("60").env(
            "ZZ_PATH",
            format!("/install/versions/{variable}/commands:/bin"),
        ));

        let found = naming(&[&program, &cwd, &argument, &variable, &nobody]);

        assert_eq!(found.get(&program), Some(&vec![runs_it.0.id()]));
        assert_eq!(found.get(&cwd), Some(&vec![works_there.0.id()]));
        assert_eq!(found.get(&argument), Some(&vec![given_it.0.id()]));
        assert_eq!(found.get(&variable), Some(&vec![on_its_path.0.id()]));
        assert_eq!(found.get(&nobody), None);
    }

    #[test]
    fn a_process_whose_name_the_kernel_cut_inside_a_character_is_not_missed() {
        let folder = tempfile::tempdir().unwrap();
        let release = name("cut");
        std::fs::create_dir(folder.path().join(&release)).unwrap();
        // 15 bytes end inside the last character the kernel keeps.
        let copied = folder.path().join(&release).join("deploy-서버시작");
        std::fs::copy("/bin/sleep", &copied).unwrap();
        let running = sleeping(Command::new(&copied).arg("60"));
        let stat = std::fs::read(format!("/proc/{}/stat", running.0.id())).unwrap();
        assert!(std::str::from_utf8(&stat).is_err());

        assert_eq!(
            naming(&[&release]).get(&release),
            Some(&vec![running.0.id()])
        );
        let (listed, _) = super::super::listing::list(usize::MAX).unwrap();
        assert!(listed.iter().any(|process| process.pid == running.0.id()));
    }

    #[test]
    fn a_program_removed_under_its_process_is_still_named() {
        let folder = tempfile::tempdir().unwrap();
        let program = name("removed");
        std::fs::create_dir(folder.path().join(&program)).unwrap();
        let copied = folder.path().join(&program).join("sleep");
        std::fs::copy("/bin/sleep", &copied).unwrap();
        let running = sleeping(Command::new(&copied).arg("60"));
        std::fs::remove_dir_all(copied.parent().unwrap()).unwrap();

        assert!(Path::new(&format!("/proc/{}", running.0.id())).exists());
        assert!(naming(&[&program])[&program].contains(&running.0.id()));
    }

    #[test]
    fn a_program_whose_folder_moved_is_named_by_where_it_is_now() {
        let folder = tempfile::tempdir().unwrap();
        let release = name("moved");
        let versions = folder.path().join("versions").join(&release);
        std::fs::create_dir_all(&versions).unwrap();
        let copied = versions.join("sleep");
        std::fs::copy("/bin/sleep", &copied).unwrap();
        // Started by a name that says nothing, so only the program it runs does.
        let alias = folder.path().join("alias");
        std::os::unix::fs::symlink(&copied, &alias).unwrap();
        let running = sleeping(Command::new(&alias).arg("60"));

        std::fs::rename(
            &versions,
            folder.path().join(format!(".remove.{release}.0a1b2c3d")),
        )
        .unwrap();

        assert_eq!(
            naming(&[&release]).get(&release),
            Some(&vec![running.0.id()])
        );
    }

    #[test]
    fn what_the_kernel_hides_and_a_process_that_exited_are_no_errors() {
        // The first process's program and environment are hidden from every
        // user but its own.
        assert!(linux::shown(1).is_ok());
        assert!(linux::shown(u32::MAX).unwrap().is_empty());
    }
}
