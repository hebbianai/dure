//! What the Linux AppImage launcher changes in the app's environment, and the
//! person's values that undo it.
//!
//! The AppImage runtime names the image. Its AppRun and GTK hook put the
//! image's folders in front of the library, Python, Perl, Qt, GStreamer, GTK
//! and data search paths and set values of their own. The app's own libraries
//! need all of that, so the app keeps it. The Hmux Hosts and the Dure CLI the
//! app starts run the person's programs, so they get the person's values back
//! through `hebbian_bounded_process::launcher_environment`.
//!
//! Every value and list entry inside the image's folder is the launcher's,
//! whichever variable holds it, so one a later launcher adds is undone too.
//! The tables below name only what that rule cannot see.

use hebbian_bounded_process::launcher_environment::{self, PersonValue};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Values the launcher sets that do not name the image's folder. The person's
/// value, if any, is lost.
const LAUNCHER_VALUES: &[&str] = &[
    // The AppImage runtime.
    "APPIMAGE",
    "ARGV0",
    "OWD",
    // AppRun.
    "PYTHONDONTWRITEBYTECODE",
    // The GTK hook.
    "GTK_THEME",
];

/// An entry the launcher puts right after the image's folders in a list.
const LAUNCHER_ENTRIES: &[(&str, &str)] = &[
    // The GTK hook adds the system's data folder.
    ("XDG_DATA_DIRS", "/usr/share"),
];

/// Lists in which an empty entry stands for the current folder.
const SEARCH_LISTS: &[&str] = &["PATH", "LD_LIBRARY_PATH", "PYTHONPATH", "PERLLIB"];

/// The folder of the image `executable` runs from, as `APPDIR` spells it and
/// as the file system resolves it, for AppRun names it the second way; `None`
/// outside an AppImage. An image's folder holds its AppRun, so an `APPDIR`
/// left over in the person's environment names no image.
fn launcher_image(
    environment: &BTreeMap<OsString, OsString>,
    executable: &Path,
) -> Option<Vec<PathBuf>> {
    let named = PathBuf::from(environment.get(OsStr::new("APPDIR"))?);
    if !named.is_absolute() || !named.join("AppRun").exists() {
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

/// The person's value of every variable the launcher changed.
fn person_values(
    environment: &BTreeMap<OsString, OsString>,
    image: &[PathBuf],
) -> Vec<PersonValue> {
    environment
        .iter()
        .filter_map(|(name, value)| person_value(name, value, image))
        .collect()
}

/// An entry of the run the launcher puts in front of a list.
enum RunEntry<'a> {
    /// A folder inside the image, by its path there.
    Inside(&'a Path),
    /// The launcher's own entry for the list.
    Own(&'a OsStr),
}

/// The person's value of `name`, or `None` when the launcher left it alone.
/// What remains of a list without the launcher's entries is the person's; no
/// value is left when the person had none.
fn person_value(name: &OsStr, value: &OsStr, image: &[PathBuf]) -> Option<PersonValue> {
    let named = |names: &[&str]| names.iter().any(|candidate| name == *candidate);
    if named(LAUNCHER_VALUES) {
        return Some((name.to_owned(), None));
    }
    let entries = std::env::split_paths(value).collect::<Vec<_>>();
    let run = launcher_run(name, &entries, image);
    // An update relaunches the app from its own environment, so the run the
    // launcher made for the earlier image follows, inside that image's folder.
    let mut rest = &entries[run.len()..];
    while !run.is_empty() && repeats(&run, rest, image) {
        rest = &rest[run.len()..];
    }
    let mut list = rest
        .iter()
        .filter(|entry| !image.iter().any(|folder| entry.starts_with(folder)))
        .collect::<Vec<_>>();
    if list.len() == entries.len() {
        return None;
    }
    if named(SEARCH_LISTS) {
        list.retain(|entry| !entry.as_os_str().is_empty());
    }
    let person_value = if list.iter().all(|entry| entry.as_os_str().is_empty()) {
        None
    } else {
        std::env::join_paths(list).ok()
    };
    Some((name.to_owned(), person_value))
}

/// The run of the image's folders and the launcher's own entry at the front
/// of `entries`; empty when it holds no folder of the image.
fn launcher_run<'a>(name: &OsStr, entries: &'a [PathBuf], image: &[PathBuf]) -> Vec<RunEntry<'a>> {
    let own = LAUNCHER_ENTRIES
        .iter()
        .find(|(list, _)| name == *list)
        .map(|(_, entry)| OsStr::new(entry));
    let run = entries
        .iter()
        .map_while(|entry| {
            let inside = image
                .iter()
                .find_map(|folder| entry.strip_prefix(folder).ok());
            match inside {
                Some(path) => Some(RunEntry::Inside(path)),
                None => {
                    (Some(entry.as_os_str()) == own).then_some(RunEntry::Own(entry.as_os_str()))
                }
            }
        })
        .collect::<Vec<_>>();
    if run.iter().any(|entry| matches!(entry, RunEntry::Inside(_))) {
        run
    } else {
        Vec::new()
    }
}

/// Whether `entries` begin with `run` again, inside one other folder beside
/// the image's: the AppImage runtime makes each image's folder in the same
/// temporary folder.
fn repeats(run: &[RunEntry], entries: &[PathBuf], image: &[PathBuf]) -> bool {
    let beside_image = |folder: &Path| {
        folder
            .parent()
            .is_some_and(|parent| image.iter().any(|own| own.parent() == Some(parent)))
    };
    let mut folder = None;
    run.len() <= entries.len()
        && run
            .iter()
            .zip(entries)
            .all(|(expected, entry)| match expected {
                RunEntry::Own(own) => entry.as_os_str() == *own,
                RunEntry::Inside(path) => {
                    let Some(candidate) = entry.ancestors().nth(path.components().count()) else {
                        return false;
                    };
                    entry.ends_with(path)
                        && beside_image(candidate)
                        && *folder.get_or_insert(candidate) == candidate
                }
            })
}

/// Working-folder candidates the person had before AppRun moved the app into
/// the image's `usr` folder: `OWD` (where they launched from) when outside
/// the image, then `HOME` when outside the image.
fn person_working_directories(
    environment: &BTreeMap<OsString, OsString>,
    image: &[PathBuf],
) -> Vec<PathBuf> {
    let inside_image = |candidate: &Path| image.iter().any(|folder| candidate.starts_with(folder));
    let mut directories = Vec::new();
    for name in ["OWD", "HOME"] {
        let Some(value) = environment.get(OsStr::new(name)) else {
            continue;
        };
        let path = PathBuf::from(value);
        if !path.is_absolute() || inside_image(&path) {
            continue;
        }
        if std::fs::canonicalize(&path)
            .ok()
            .as_deref()
            .is_some_and(inside_image)
        {
            continue;
        }
        if !directories.contains(&path) {
            directories.push(path);
        }
    }
    directories
}

/// Records the person's environment and working folder for the programs the
/// app starts for the person. Call once at startup, before the app starts any.
pub(crate) fn record_person_environment() {
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let environment = std::env::vars_os().collect();
    let Some(image) = launcher_image(&environment, &executable) else {
        return;
    };
    let working_directories = person_working_directories(&environment, &image);
    if !working_directories.is_empty() {
        launcher_environment::record_working_directories(working_directories);
    }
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
    /// The image an update replaced.
    const EARLIER: &str = "/tmp/.mount_Dure_0Kx81b";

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
            .map(|(name, value)| {
                let value = value
                    .replace("{image}", image)
                    .replace("{earlier}", EARLIER);
                (name.into(), value.into())
            })
            .collect()
    }

    fn image_at(folder: &str) -> Vec<PathBuf> {
        vec![PathBuf::from(folder)]
    }

    /// `environment` as the programs the app starts from `image` get it.
    fn given_back(
        mut environment: BTreeMap<OsString, OsString>,
        image: &[PathBuf],
    ) -> BTreeMap<OsString, OsString> {
        for (name, value) in person_values(&environment, image) {
            match value {
                Some(value) => environment.insert(name, value),
                None => environment.remove(&name),
            };
        }
        environment
    }

    #[test]
    fn the_app_s_programs_get_the_person_s_environment_back() {
        let mut person = environment(PERSON, IMAGE);
        // The GTK hook replaced the person's theme, so it can only be removed.
        person.remove(OsStr::new("GTK_THEME"));
        assert_eq!(
            given_back(environment(APP, IMAGE), &image_at(IMAGE)),
            person
        );
    }

    #[test]
    fn lists_the_person_did_not_have_are_removed_again() {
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
            given_back(environment(&app, IMAGE), &image_at(IMAGE)),
            environment(&[("PATH", "/usr/bin:/bin")], IMAGE)
        );
    }

    #[test]
    fn search_lists_keep_no_empty_entry() {
        // The person's lists began or ended with a separator, or were empty.
        let app = [
            ("PATH", "{image}/usr/bin/:{image}/sbin/::/usr/bin"),
            ("LD_LIBRARY_PATH", "{image}/usr/lib/:/opt/person/lib:"),
            ("PYTHONPATH", "{image}/usr/share/pyshared/:"),
            ("PERLLIB", "{image}/usr/share/perl5/::/opt/person/perl::"),
            // Elsewhere an empty entry can mean something, so it stays.
            ("MANPATH", "{image}/usr/share/man::/usr/share/man"),
        ];
        assert_eq!(
            given_back(environment(&app, IMAGE), &image_at(IMAGE)),
            environment(
                &[
                    ("LD_LIBRARY_PATH", "/opt/person/lib"),
                    ("MANPATH", ":/usr/share/man"),
                    ("PATH", "/usr/bin"),
                    ("PERLLIB", "/opt/person/perl"),
                ],
                IMAGE
            )
        );
    }

    #[test]
    fn anything_else_inside_the_image_is_the_launcher_s() {
        let app = [
            (
                "FUTURE_PLUGIN_PATH",
                "{image}/usr/lib/future:/opt/person/future",
            ),
            ("FUTURE_MODULE_FILE", "{image}/usr/lib/future/modules.cache"),
            ("FUTURE_PREFIX", "{image}"),
            // Values outside the image stay, whatever they look like.
            ("EDITOR", "/usr/bin/vi"),
            ("PROXY", "http://proxy.example:8080"),
            ("THEME", "Adwaita:dark"),
        ];
        assert_eq!(
            given_back(environment(&app, IMAGE), &image_at(IMAGE)),
            environment(
                &[
                    ("EDITOR", "/usr/bin/vi"),
                    ("FUTURE_PLUGIN_PATH", "/opt/person/future"),
                    ("PROXY", "http://proxy.example:8080"),
                    ("THEME", "Adwaita:dark"),
                ],
                IMAGE
            )
        );
    }

    #[test]
    fn an_update_s_relaunch_leaves_no_entry_of_the_earlier_image() {
        // The updated app starts from the earlier app's environment, so each
        // list holds the launcher's run for this image, then for the earlier.
        let app = [
            (
                "PATH",
                "{image}/usr/bin/:{image}/sbin/:{earlier}/usr/bin/:{earlier}/sbin/:/usr/bin",
            ),
            (
                "LD_LIBRARY_PATH",
                "{image}/usr/lib/:{image}/lib64/:{earlier}/usr/lib/:{earlier}//lib64:/opt/person/lib",
            ),
            (
                "XDG_DATA_DIRS",
                "{image}/usr/share/:{image}/usr/share:/usr/share:{earlier}/usr/share/:{earlier}/usr/share:/usr/share:/usr/share/person",
            ),
            (
                "GST_PLUGIN_SYSTEM_PATH",
                "{image}/usr/lib/gstreamer:{earlier}/usr/lib/gstreamer:",
            ),
            // Two updates in a row.
            (
                "PERLLIB",
                "{image}/usr/share/perl5/:{earlier}/usr/share/perl5/:/tmp/.mount_older/usr/share/perl5/:/opt/person/perl",
            ),
            // The same folders elsewhere than beside the image are the
            // person's.
            (
                "PYTHONPATH",
                "{image}/usr/share/pyshared/:/opt/other/usr/share/pyshared/:/opt/person/py",
            ),
            ("GST_PLUGIN_PATH", "{image}/usr/lib/gst:/usr/lib/gst:/opt/person/gst"),
        ];
        assert_eq!(
            given_back(environment(&app, IMAGE), &image_at(IMAGE)),
            environment(
                &[
                    ("LD_LIBRARY_PATH", "/opt/person/lib"),
                    ("PATH", "/usr/bin"),
                    ("PERLLIB", "/opt/person/perl"),
                    ("GST_PLUGIN_PATH", "/usr/lib/gst:/opt/person/gst"),
                    (
                        "PYTHONPATH",
                        "/opt/other/usr/share/pyshared/:/opt/person/py"
                    ),
                    ("XDG_DATA_DIRS", "/usr/share/person"),
                ],
                IMAGE
            )
        );
    }

    /// A folder laid out as an image's: its AppRun and the app's program.
    fn image_folder(parent: &Path) -> (PathBuf, PathBuf) {
        let folder = parent.join("image");
        std::fs::create_dir_all(folder.join("usr/bin")).unwrap();
        std::fs::write(folder.join("AppRun"), "").unwrap();
        let program = folder.join("usr/bin/dure-desktop");
        (folder, program)
    }

    fn with_appdir(folder: &Path) -> BTreeMap<OsString, OsString> {
        BTreeMap::from([("APPDIR".into(), folder.into())])
    }

    #[test]
    fn only_a_program_inside_an_image_s_folder_runs_from_the_image() {
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let (folder, program) = image_folder(&root);
        assert_eq!(
            launcher_image(&with_appdir(&folder), &program),
            Some(vec![folder.clone()])
        );
        let outside = Path::new("/usr/bin/dure-desktop");
        assert_eq!(launcher_image(&with_appdir(&folder), outside), None);
        // Another folder whose name starts like the image's.
        let sibling = root.join("image-other/usr/bin/dure-desktop");
        assert_eq!(launcher_image(&with_appdir(&folder), &sibling), None);
        assert_eq!(launcher_image(&BTreeMap::new(), &program), None);
        let relative = BTreeMap::from([("APPDIR".into(), "image".into())]);
        assert_eq!(launcher_image(&relative, &program), None);
        // A folder without AppRun is no image, as with `APPDIR=/usr` left over
        // when the installed package runs from `/usr/bin`.
        assert_eq!(launcher_image(&with_appdir(&root), &program), None);
    }

    /// AppRun names the image by its resolved folder, while `APPDIR` can reach
    /// it through a link.
    #[cfg(unix)]
    #[test]
    fn both_spellings_of_the_image_s_folder_are_the_launcher_s() {
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let (resolved, program) = image_folder(&root);
        let linked = root.join("linked-image");
        std::os::unix::fs::symlink(&resolved, &linked).unwrap();
        let image = launcher_image(&with_appdir(&linked), &program).unwrap();
        assert_eq!(image, [linked.clone(), resolved.clone()]);
        let (resolved, linked) = (resolved.to_str().unwrap(), linked.to_str().unwrap());
        let app = environment(
            &[(
                "LD_LIBRARY_PATH",
                &format!("{resolved}/usr/lib/:{linked}//usr/lib:/opt/person/lib"),
            )],
            resolved,
        );
        assert_eq!(
            given_back(app, &image),
            environment(&[("LD_LIBRARY_PATH", "/opt/person/lib")], resolved)
        );
    }

    #[test]
    fn person_working_directories_prefer_owd_then_home_and_skip_the_image() {
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let (folder, _) = image_folder(&root);
        let owd = root.join("launch-dir");
        let home = root.join("home-dir");
        std::fs::create_dir_all(&owd).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let image = vec![folder.clone()];

        let both = BTreeMap::from([
            ("OWD".into(), owd.clone().into()),
            ("HOME".into(), home.clone().into()),
        ]);
        assert_eq!(
            person_working_directories(&both, &image),
            vec![owd.clone(), home.clone()]
        );

        let same = BTreeMap::from([
            ("OWD".into(), home.clone().into()),
            ("HOME".into(), home.clone().into()),
        ]);
        assert_eq!(
            person_working_directories(&same, &image),
            vec![home.clone()]
        );

        let inside = BTreeMap::from([
            ("OWD".into(), folder.join("usr").into()),
            ("HOME".into(), home.clone().into()),
        ]);
        assert_eq!(
            person_working_directories(&inside, &image),
            vec![home.clone()]
        );

        let relative = BTreeMap::from([
            ("OWD".into(), "relative".into()),
            ("HOME".into(), home.clone().into()),
        ]);
        assert_eq!(
            person_working_directories(&relative, &image),
            vec![home.clone()]
        );

        #[cfg(unix)]
        {
            let link_to_image = root.join("link-to-image");
            std::os::unix::fs::symlink(folder.join("usr"), &link_to_image).unwrap();
            let linked = BTreeMap::from([
                ("OWD".into(), link_to_image.into()),
                ("HOME".into(), home.clone().into()),
            ]);
            assert_eq!(
                person_working_directories(&linked, &image),
                vec![home.clone()]
            );
        }
    }

    const PROBE_OUTPUT: &str = "DURE_TEST_APPIMAGE_LAUNCHER_PROBE_OUTPUT";

    /// Runs as the stand-in app process under the launcher's environment:
    /// starts up as the app does, then creates a session through a runtime
    /// that records the environment and working folder its Host would get and
    /// runs Python there.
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
                "#!/bin/sh\n{{ python3 -c 1 && echo python-ok; printf 'PROBE_CWD=%s\\n' \"$(pwd -P)\"; env; }} > '{}' 2>&1\ncat >/dev/null\nexit 17\n",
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
        // The test program stands in for the app inside an image's folder.
        let executable = std::env::current_exe().unwrap();
        let image_parent = tempfile::tempdir_in(executable.parent().unwrap()).unwrap();
        let (folder, program) = image_folder(image_parent.path());
        std::fs::hard_link(&executable, &program).unwrap();
        let image = folder.to_str().unwrap().to_owned();
        let directory = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(directory.path()).unwrap();
        let owd = root.join("launch-dir");
        let home = root.join("home-dir");
        std::fs::create_dir_all(&owd).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let output = root.join("session-environment");
        let mut app = environment(APP, &image);
        app.insert("HOME".into(), home.clone().into());
        app.insert("OWD".into(), owd.clone().into());
        app.insert(
            "PATH".into(),
            format!("{image}/usr/bin/:/usr/bin:/bin").into(),
        );
        let status = std::process::Command::new(&program)
            .args([
                "--exact",
                "appimage_launcher::tests::appimage_launcher_probe",
                "--test-threads=1",
            ])
            .current_dir(folder.join("usr"))
            .env_clear()
            .envs(app.clone())
            .env(PROBE_OUTPUT, &output)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());

        let session = std::fs::read_to_string(&output).unwrap();
        assert!(session.lines().any(|line| line == "python-ok"), "{session}");
        let session = session
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(session.get("PROBE_CWD"), Some(&owd.to_str().unwrap()));
        for (name, value) in &session {
            assert!(!value.contains(&image), "{name} names the image's folder");
        }
        for name in [
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "GTK_THEME",
            "OWD",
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

        // When OWD is missing, the broker falls back to HOME instead of AppRun's usr folder.
        app.insert("OWD".into(), root.join("missing-owd").into());
        let fallback_output = root.join("session-fallback");
        let status = std::process::Command::new(&program)
            .args([
                "--exact",
                "appimage_launcher::tests::appimage_launcher_probe",
                "--test-threads=1",
            ])
            .current_dir(folder.join("usr"))
            .env_clear()
            .envs(app)
            .env(PROBE_OUTPUT, &fallback_output)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let fallback = std::fs::read_to_string(&fallback_output).unwrap();
        let fallback = fallback
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(fallback.get("PROBE_CWD"), Some(&home.to_str().unwrap()));
    }
}
