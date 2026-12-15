//! What the Linux AppImage launcher changes in the app's environment, and the
//! person's values that undo it.
//!
//! The AppImage runtime names the image. Its AppRun and GTK hook put the
//! image's folders in front of the library, Python, Perl, Qt, GStreamer, GTK
//! and data search paths and set values of their own. The app's own libraries
//! need all of that, so the app keeps it. The Hmux Hosts and the Dure CLI the
//! app starts run the person's programs, so they get the person's values back
//! through `hebbian_bounded_process::launcher_environment`.

use hebbian_bounded_process::launcher_environment::{self, PersonValue};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// How the launcher changes a variable.
enum Change {
    /// It sets its own value, and the person's value, if any, is lost.
    Sets,
    /// It puts the image's folders, then these entries, in front of the
    /// person's list.
    Prepends(&'static [&'static str]),
}

const LAUNCHER_VARIABLES: &[(&str, Change)] = &[
    // The AppImage runtime.
    ("APPDIR", Change::Sets),
    ("APPIMAGE", Change::Sets),
    ("ARGV0", Change::Sets),
    ("OWD", Change::Sets),
    // AppRun.
    ("PYTHONHOME", Change::Sets),
    ("PYTHONDONTWRITEBYTECODE", Change::Sets),
    ("PATH", Change::Prepends(&[])),
    ("LD_LIBRARY_PATH", Change::Prepends(&[])),
    ("PYTHONPATH", Change::Prepends(&[])),
    ("PERLLIB", Change::Prepends(&[])),
    ("QT_PLUGIN_PATH", Change::Prepends(&[])),
    ("GST_PLUGIN_SYSTEM_PATH", Change::Prepends(&[])),
    ("GST_PLUGIN_SYSTEM_PATH_1_0", Change::Prepends(&[])),
    // AppRun after the GTK hook, which adds the system's data folder too.
    ("GSETTINGS_SCHEMA_DIR", Change::Prepends(&[])),
    ("XDG_DATA_DIRS", Change::Prepends(&["/usr/share"])),
    // The GTK hook.
    ("GTK_DATA_PREFIX", Change::Sets),
    ("GTK_THEME", Change::Sets),
    ("GI_TYPELIB_PATH", Change::Sets),
    ("GIO_MODULE_DIR", Change::Sets),
    ("GTK_EXE_PREFIX", Change::Sets),
    ("GTK_PATH", Change::Sets),
    ("GTK_IM_MODULE_FILE", Change::Sets),
    ("GDK_PIXBUF_MODULE_FILE", Change::Sets),
];

/// The folder of the image `executable` runs from, as `APPDIR` spells it and
/// as the file system resolves it, for AppRun names it the second way; `None`
/// outside an AppImage.
fn launcher_image(
    environment: &BTreeMap<OsString, OsString>,
    executable: &Path,
) -> Option<Vec<PathBuf>> {
    let named = PathBuf::from(environment.get(OsStr::new("APPDIR"))?);
    if !named.is_absolute() {
        return None;
    }
    let mut image = vec![named];
    if let Ok(resolved) = std::fs::canonicalize(&image[0]) {
        if resolved != image[0] {
            image.push(resolved);
        }
    }
    image
        .iter()
        .any(|folder| executable.starts_with(folder))
        .then_some(image)
}

/// The person's value of each variable the launcher changed, in the order of
/// [`LAUNCHER_VARIABLES`].
fn person_values(
    environment: &BTreeMap<OsString, OsString>,
    image: &[PathBuf],
) -> Vec<PersonValue> {
    LAUNCHER_VARIABLES
        .iter()
        .filter_map(|(name, change)| {
            let value = environment.get(OsStr::new(name))?;
            let person_value = match change {
                Change::Sets => None,
                Change::Prepends(entries) => person_list(value, image, entries),
            };
            (person_value.as_ref() != Some(value)).then(|| (OsString::from(name), person_value))
        })
        .collect()
}

/// `value` without the image's folders and the launcher's `entries` in front
/// of the person's list; `None` when the person had none.
fn person_list(value: &OsStr, image: &[PathBuf], entries: &[&str]) -> Option<OsString> {
    let mut list = std::env::split_paths(value)
        .filter(|entry| !image.iter().any(|folder| entry.starts_with(folder)))
        .collect::<Vec<_>>();
    for entry in entries {
        if list
            .first()
            .is_some_and(|first| first.as_os_str() == *entry)
        {
            list.remove(0);
        }
    }
    if list.iter().all(|entry| entry.as_os_str().is_empty()) {
        return None;
    }
    std::env::join_paths(list).ok()
}

/// Records the person's values for the programs the app starts for the
/// person. Call once at startup, before the app starts any.
pub(crate) fn record_person_environment() {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let environment = std::env::vars_os().collect();
    let Some(image) = launcher_image(&environment, &executable) else {
        return;
    };
    let person_values = person_values(&environment, &image);
    if person_values.is_empty() {
        return;
    }
    // Names only: values can hold account locations.
    let names = person_values
        .iter()
        .map(|(name, _)| name.to_string_lossy())
        .collect::<Vec<_>>();
    eprintln!(
        "[app-startup] appimage_launcher_environment_given_back: {}",
        names.join(",")
    );
    launcher_environment::record(person_values);
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "/tmp/appimage_extracted_f0e51818";

    /// What the released AppImage's launcher made of [`PERSON`] for the app.
    const APP: &[(&str, &str)] = &[
        ("APPDIR", "{image}"),
        ("APPIMAGE", "/tmp/app.AppImage"),
        ("ARGV0", "/tmp/app.AppImage"),
        ("DISPLAY", ":99"),
        ("GDK_PIXBUF_MODULE_FILE", "{image}//usr/lib/gdk-pixbuf-2.0/2.10.0/loaders.cache"),
        ("GIO_MODULE_DIR", "{image}//usr/lib/gio/modules"),
        ("GI_TYPELIB_PATH", "{image}//usr/lib/girepository-1.0"),
        (
            "GSETTINGS_SCHEMA_DIR",
            "{image}/usr/share/glib-2.0/schemas/:{image}//usr/share/glib-2.0/schemas",
        ),
        ("GST_PLUGIN_SYSTEM_PATH", "{image}/usr/lib/gstreamer:"),
        ("GST_PLUGIN_SYSTEM_PATH_1_0", "{image}/usr/lib/gstreamer-1.0:"),
        ("GTK_DATA_PREFIX", "{image}"),
        ("GTK_EXE_PREFIX", "{image}//usr"),
        ("GTK_IM_MODULE_FILE", "{image}//usr/lib/gtk-3.0/3.0.0/immodules.cache"),
        ("GTK_PATH", "{image}//usr/lib/gtk-3.0"),
        ("GTK_THEME", "Adwaita:light"),
        ("HOME", "/home/person"),
        (
            "LD_LIBRARY_PATH",
            "{image}/usr/lib/:{image}/usr/lib/i386-linux-gnu/:{image}/usr/lib/x86_64-linux-gnu/:{image}/usr/lib32/:{image}/usr/lib64/:{image}/lib/:{image}/lib/i386-linux-gnu/:{image}/lib/x86_64-linux-gnu/:{image}/lib32/:{image}/lib64/:/opt/person/lib",
        ),
        (
            "PATH",
            "{image}/usr/bin/:{image}/usr/sbin/:{image}/usr/games/:{image}/bin/:{image}/sbin/:/usr/local/bin:/usr/bin:/bin",
        ),
        ("PERLLIB", "{image}/usr/share/perl5/:{image}/usr/lib/perl5/:"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PYTHONHOME", "{image}/usr/"),
        ("PYTHONPATH", "{image}/usr/share/pyshared/:/opt/person/py"),
        (
            "QT_PLUGIN_PATH",
            "{image}/usr/lib/qt4/plugins/:{image}/usr/lib/x86_64-linux-gnu/qt5/plugins/:",
        ),
        ("SHELL", "/bin/bash"),
        (
            "XDG_DATA_DIRS",
            "{image}/usr/share/:{image}/usr/share:/usr/share:/usr/share/person:/usr/local/share/:/usr/share/",
        ),
    ];

    /// The environment the person started the AppImage with.
    const PERSON: &[(&str, &str)] = &[
        ("DISPLAY", ":99"),
        ("GTK_THEME", "Person:dark"),
        ("HOME", "/home/person"),
        ("LD_LIBRARY_PATH", "/opt/person/lib"),
        ("PATH", "/usr/local/bin:/usr/bin:/bin"),
        ("PYTHONPATH", "/opt/person/py"),
        ("SHELL", "/bin/bash"),
        (
            "XDG_DATA_DIRS",
            "/usr/share/person:/usr/local/share/:/usr/share/",
        ),
    ];

    fn environment(entries: &[(&str, &str)], image: &str) -> BTreeMap<OsString, OsString> {
        entries
            .iter()
            .map(|(name, value)| (name.into(), value.replace("{image}", image).into()))
            .collect()
    }

    /// `environment` as the app's programs get it when the app runs
    /// `executable`.
    fn given_back(
        mut environment: BTreeMap<OsString, OsString>,
        executable: &Path,
    ) -> BTreeMap<OsString, OsString> {
        let Some(image) = launcher_image(&environment, executable) else {
            return environment;
        };
        for (name, value) in person_values(&environment, &image) {
            match value {
                Some(value) => environment.insert(name, value),
                None => environment.remove(&name),
            };
        }
        environment
    }

    #[test]
    fn the_app_s_programs_get_the_person_s_environment_back() {
        let executable = Path::new(IMAGE).join("usr/bin/dure-desktop");
        let mut person = environment(PERSON, IMAGE);
        // The GTK hook replaced the person's theme, so it can only be removed.
        person.remove(OsStr::new("GTK_THEME"));
        assert_eq!(given_back(environment(APP, IMAGE), &executable), person);
    }

    #[test]
    fn lists_the_person_did_not_have_are_removed_again() {
        let executable = Path::new(IMAGE).join("usr/bin/dure-desktop");
        let app = [
            ("APPDIR", "{image}"),
            ("LD_LIBRARY_PATH", "{image}/usr/lib/:{image}/lib64/:"),
            (
                "XDG_DATA_DIRS",
                "{image}/usr/share/:{image}/usr/share:/usr/share:",
            ),
            ("PATH", "{image}/usr/bin/:/usr/bin:/bin"),
        ];
        assert_eq!(
            given_back(environment(&app, IMAGE), &executable),
            environment(&[("PATH", "/usr/bin:/bin")], IMAGE)
        );
    }

    #[test]
    fn a_program_outside_the_image_changes_nothing() {
        let app = environment(APP, IMAGE);
        assert_eq!(
            given_back(app.clone(), Path::new("/usr/bin/dure-desktop")),
            app
        );
        // Another image's folder whose name starts like this one's.
        let sibling = format!("{IMAGE}-other/usr/bin/dure-desktop");
        assert_eq!(given_back(app.clone(), Path::new(&sibling)), app);
        let mut without_image = app;
        without_image.remove(OsStr::new("APPDIR"));
        let executable = Path::new(IMAGE).join("usr/bin/dure-desktop");
        assert_eq!(
            given_back(without_image.clone(), &executable),
            without_image
        );
    }

    /// AppRun names the image by its resolved folder, while `APPDIR` can reach
    /// it through a link.
    #[cfg(unix)]
    #[test]
    fn both_spellings_of_the_image_s_folder_are_the_launcher_s() {
        let directory = tempfile::tempdir().unwrap();
        let resolved = std::fs::canonicalize(directory.path())
            .unwrap()
            .join("image");
        std::fs::create_dir(&resolved).unwrap();
        let linked = directory.path().join("linked-image");
        std::os::unix::fs::symlink(&resolved, &linked).unwrap();
        let (resolved, linked) = (resolved.to_str().unwrap(), linked.to_str().unwrap());
        let app = environment(
            &[
                ("APPDIR", linked),
                (
                    "LD_LIBRARY_PATH",
                    &format!("{resolved}/usr/lib/:{linked}//usr/lib:/opt/person/lib"),
                ),
            ],
            resolved,
        );
        let executable = Path::new(resolved).join("usr/bin/dure-desktop");
        assert_eq!(
            given_back(app, &executable),
            environment(&[("LD_LIBRARY_PATH", "/opt/person/lib")], resolved)
        );
    }

    const PROBE_OUTPUT: &str = "DURE_TEST_APPIMAGE_LAUNCHER_PROBE_OUTPUT";

    /// Runs as the stand-in app process under the launcher's environment:
    /// starts up as the app does, then creates a session through a runtime
    /// that records the environment its Host would get and runs Python there.
    #[cfg(unix)]
    #[test]
    fn appimage_launcher_probe() {
        use std::os::unix::fs::PermissionsExt;
        let Some(output) = std::env::var_os(PROBE_OUTPUT) else {
            return;
        };
        record_person_environment();
        let output = PathBuf::from(output);
        let runtime = output.with_file_name("hmux-runtime");
        std::fs::write(
            &runtime,
            format!(
                "#!/bin/sh\n{{ python3 -c 1 && echo python-ok; env; }} > '{}' 2>&1\ncat >/dev/null\nexit 17\n",
                output.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let request = hmux_client::ManagedCreateRequest::new(
            "create-1",
            "session-1",
            "workspace-1",
            "provider-1",
            hmux_client::PermissionMode::Default,
            "/tmp",
            vec!["/bin/sh".into()],
            24,
            80,
        )
        .unwrap();
        // The runtime only records, so no session comes back.
        assert!(hmux_client::ManagedSessionCreator::new(&runtime)
            .create(request)
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_session_started_from_the_appimage_gets_the_person_s_environment() {
        let executable = std::env::current_exe().unwrap();
        // The test program stands in for the app inside the image.
        let image = executable.parent().unwrap().to_str().unwrap().to_owned();
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("session-environment");
        let mut app = environment(APP, &image);
        app.insert(
            "PATH".into(),
            format!("{image}/usr/bin/:/usr/bin:/bin").into(),
        );
        let status = std::process::Command::new(&executable)
            .args([
                "--exact",
                "appimage_launcher::tests::appimage_launcher_probe",
                "--test-threads=1",
            ])
            .env_clear()
            .envs(app)
            .env(PROBE_OUTPUT, &output)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());

        let session = std::fs::read_to_string(output).unwrap();
        assert!(session.lines().any(|line| line == "python-ok"), "{session}");
        let session = session
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect::<BTreeMap<_, _>>();
        for (name, value) in &session {
            assert!(!value.contains(&image), "{name} names the image's folder");
        }
        for name in [
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "GTK_THEME",
            "PYTHONDONTWRITEBYTECODE",
        ] {
            assert!(!session.contains_key(name), "{name} reached the session");
        }
        assert_eq!(session.get("LD_LIBRARY_PATH"), Some(&"/opt/person/lib"));
        assert_eq!(session.get("PYTHONPATH"), Some(&"/opt/person/py"));
        assert_eq!(session.get("PATH"), Some(&"/usr/bin:/bin"));
        assert_eq!(
            session.get("XDG_DATA_DIRS"),
            Some(&"/usr/share/person:/usr/local/share/:/usr/share/")
        );
    }
}
