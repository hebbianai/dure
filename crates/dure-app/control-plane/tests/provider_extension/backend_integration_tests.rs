use super::*;
use crate::fixture_executable::write_fixture_executable;
use crate::source::provider_extension::backend_integration::{NotWritten, publish_at};
use dure_app::MANAGED_HOOK_PROVIDERS_V1;
#[cfg(unix)]
use dure_app::managed_hook_integration_v1;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::process::Command;

use BackendIntegration::{AppPublished, Published, Unavailable};
use ProviderRuntimeIntegrationRequirement as Requirement;

const CHANNEL: &str = "dev-backend-claude-fixture";

fn claude() -> ProviderIdV1 {
    ProviderIdV1::new("claude").unwrap()
}

fn codex() -> ProviderIdV1 {
    ProviderIdV1::new("codex").unwrap()
}

/// A start whose person has no Codex config, as on a fresh host.
fn publish(
    source: &ChannelProviderRuntimeIntegrationSource,
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<BackendIntegration, NotWritten> {
    publish_at(
        source,
        control_plane,
        hmux_runtime,
        no_codex_config(),
        &mut LeftOutProviders::new(),
    )
}

fn no_codex_config() -> Result<PathBuf, String> {
    Ok(PathBuf::from("/nonexistent/dure-fixture/.codex"))
}

/// The stable channel in `home` after a backend's start: what it published,
/// and the source its refusals read.
fn started(
    home: &Path,
    (control_plane, hmux_runtime): &(PathBuf, PathBuf),
    codex_config: Result<PathBuf, String>,
) -> (
    Result<BackendIntegration, NotWritten>,
    ChannelProviderRuntimeIntegrationSource,
) {
    let mut source = ChannelProviderRuntimeIntegrationSource::at("stable", home.to_path_buf());
    let mut left_out = LeftOutProviders::new();
    let published = publish_at(
        &source,
        control_plane,
        hmux_runtime,
        codex_config,
        &mut left_out,
    );
    source.left_out = left_out;
    (published, source)
}

/// The file a refused start of `provider` names, and what is wrong with it.
fn named_fault(
    source: &ChannelProviderRuntimeIntegrationSource,
    provider: &str,
) -> Option<(String, &'static str)> {
    source
        .refusal(&ProviderIdV1::new(provider).unwrap())
        .and_then(|refusal| refusal.fault)
        .map(|fault| (fault.file, fault.problem))
}

/// Codex's integration as the backend published it: its launcher's path.
fn codex_launcher(source: &ChannelProviderRuntimeIntegrationSource) -> PathBuf {
    let Ok(ProviderRuntimeIntegrationV1::CommandWrapper { path }) = source.inspect(&codex()) else {
        panic!("Codex's integration is a command wrapper");
    };
    PathBuf::from(path)
}

fn owner_directory(path: &Path) -> PathBuf {
    dure_private_files::create_private_folders(path).unwrap();
    path.to_path_buf()
}

/// A backend installation: a companion that prints the subcommand it ran and
/// the broker its hook named, and an Hmux runtime.
fn installation(root: &Path, version: &str) -> (PathBuf, PathBuf) {
    let bin = root.join("versions").join(version).join("bin");
    fs::create_dir_all(&bin).unwrap();
    let control_plane = bin.join("dure-control-plane");
    write_fixture_executable(
        &control_plane,
        b"#!/bin/sh\n/usr/bin/printf '%s %s' \"$1\" \"$DURE_HMUX_RUNTIME_EXECUTABLE\"\n",
    );
    let hmux_runtime = bin.join("hmux-runtime");
    write_fixture_executable(&hmux_runtime, b"#!/bin/sh\nexit 0\n");
    (control_plane, hmux_runtime)
}

/// What Claude's hook does when Claude runs it, without a `PATH`. A shell
/// reads it rather than the kernel executing it: this process wrote it, and
/// a parallel test's fork can still hold that descriptor (`ETXTBSY`, see
/// `fixture_executable`).
#[cfg(unix)]
fn run_hook(control_dir: &Path) -> String {
    let output = Command::new("/bin/sh")
        .arg(control_dir.join("managed-claude-backend-hook.sh"))
        .env_clear()
        .env("PATH", "")
        .args(["claude", "--managed-direct", "--terminal-events"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// An app's publication: its own settings file, and a document that lists
/// the given providers.
fn app_publication(control_dir: &Path, providers: &[&str]) -> Vec<u8> {
    let settings = control_dir.join("managed-claude-settings.json");
    crate::private_record::write_bytes(&settings, b"{}\n").unwrap();
    let document = ProviderRuntimeIntegrationsV1 {
        schema_version: dure_app::PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
        channel: "stable".into(),
        integrations: providers
            .iter()
            .map(|provider| {
                (
                    ProviderIdV1::new(*provider).unwrap(),
                    ProviderRuntimeIntegrationV1::SettingsFile {
                        path: settings.to_string_lossy().into_owned(),
                    },
                )
            })
            .collect(),
    };
    let contents = serde_json::to_vec(&document).unwrap();
    let path = control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
    crate::private_record::write_bytes(&path, &contents).unwrap();
    contents
}

#[cfg(unix)]
#[test]
fn a_host_without_an_app_gets_claudes_integration_from_its_backend() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    assert_eq!(source.inspect(&claude()), Err(Requirement::DocumentMissing));
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    // A native launch of any provider the app publishes finds its
    // integration now.
    let ProviderRuntimeIntegrationV1::SettingsFile { path } = source.inspect(&claude()).unwrap()
    else {
        panic!("Claude's integration is a settings file");
    };
    let hook = home.join("managed-claude-backend-hook.sh");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        dure_app::claude_managed_hook_settings_v1(hook.to_str().unwrap())
    );
    let launcher = codex_launcher(&source);
    assert_eq!(launcher, home.join("managed-codex-backend-launch.sh"));
    assert_eq!(
        fs::read(&launcher).unwrap(),
        dure_app::codex_native_launcher_v1(&control_plane, &hmux_runtime, None).unwrap()
    );
    assert_eq!(mode(&launcher), 0o700);
    // The providers whose hooks are scripts get the files the app writes, in
    // a directory of the backend's own, naming this backend's broker.
    let hooks = home.join("managed-backend-hooks");
    assert_eq!(mode(&hooks), 0o700);
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        let rendered = managed_hook_integration_v1(provider, &hooks, &hmux_runtime)
            .unwrap()
            .unwrap();
        assert_eq!(
            source.inspect(&ProviderIdV1::new(provider).unwrap()),
            Ok(rendered.integration),
            "{provider}"
        );
        for file in rendered.files {
            let path = hooks.join(file.name);
            assert_eq!(fs::read(&path).unwrap(), file.contents, "{}", file.name);
            assert_eq!(mode(&path), file.mode, "{}", file.name);
        }
    }
    // The hook hands each event to this backend's companion and broker.
    assert_eq!(
        run_hook(&home),
        format!("managed-claude-hook {}", hmux_runtime.display())
    );
    assert_eq!(mode(&hook), 0o700);
    assert_eq!(mode(Path::new(&path)), 0o600);
    assert_eq!(
        mode(&home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)),
        0o600
    );
}

#[cfg(unix)]
#[test]
fn each_start_names_the_backend_that_runs_now_and_keeps_the_document() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");
    publish(&source, &control_plane, &hmux_runtime).unwrap();
    let document = fs::read(home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap();

    let (updated, updated_runtime) = installation(root.path(), "1.1.0");
    assert_eq!(
        publish(&source, &updated, &updated_runtime).unwrap(),
        Published
    );
    assert_eq!(
        run_hook(&home),
        format!("managed-claude-hook {}", updated_runtime.display())
    );
    assert_eq!(
        fs::read(home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap(),
        document
    );
}

#[cfg(unix)]
#[test]
fn the_backends_own_document_from_a_moved_home_is_rewritten_for_this_one() {
    let root = tempfile::tempdir().unwrap();
    let before = owner_directory(&root.path().join("before"));
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", before.clone());
    publish(&source, &control_plane, &hmux_runtime).unwrap();
    let home = root.path().join("home");
    fs::rename(&before, &home).unwrap();
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    // Its settings path names the old place, which is gone.
    assert_eq!(source.inspect(&claude()), Err(Requirement::Reference));

    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    assert_eq!(
        source.inspect(&claude()),
        Ok(ProviderRuntimeIntegrationV1::SettingsFile {
            path: home
                .join("managed-claude-backend-settings.json")
                .to_string_lossy()
                .into_owned(),
        })
    );
    assert_eq!(
        run_hook(&home),
        format!("managed-claude-hook {}", hmux_runtime.display())
    );
}

#[test]
fn an_apps_publication_is_left_as_it_is() {
    for providers in [&["claude", "codex"][..], &["codex"][..]] {
        let root = tempfile::tempdir().unwrap();
        let home = owner_directory(&root.path().join("home"));
        let published = app_publication(&home, providers);
        let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
        let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

        // Even one without Claude's: the app owns the whole document.
        assert_eq!(
            publish(&source, &control_plane, &hmux_runtime).unwrap(),
            AppPublished
        );
        assert_eq!(
            fs::read(home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap(),
            published
        );
        assert!(!home.join("managed-claude-backend-hook.sh").exists());
        assert!(!home.join("managed-claude-backend-settings.json").exists());
        assert!(!home.join("managed-codex-backend-launch.sh").exists());
    }
}

/// On an app's first start its backend runs before the app publishes. What
/// the backend wrote then must follow later updates: an agent may run it, and
/// a file that names a release keeps that release installed.
#[cfg(unix)]
#[test]
fn what_a_backend_wrote_before_the_app_published_names_the_backend_that_runs_now() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");
    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    let published = app_publication(&home, &["claude", "codex"]);

    let (control_plane, hmux_runtime) = installation(root.path(), "1.1.0");
    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        AppPublished
    );

    assert_eq!(
        fs::read(home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap(),
        published
    );
    assert_eq!(
        run_hook(&home),
        format!("managed-claude-hook {}", hmux_runtime.display())
    );
    let mut folders = vec![home];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let text = fs::read_to_string(&path).unwrap();
                assert!(!text.contains("versions/1.0.0/"), "{}", path.display());
            }
        }
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn codex_keeps_running_the_persons_own_notify_chain() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let codex_home = owner_directory(&root.path().join(".codex"));
    fs::write(
        codex_home.join("config.toml"),
        "notify = [\"/usr/local/bin/notify me\", \"--done\"]\n",
    )
    .unwrap();
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

    assert_eq!(
        publish_at(
            &source,
            &control_plane,
            &hmux_runtime,
            Ok(codex_home),
            &mut LeftOutProviders::new()
        )
        .unwrap(),
        Published
    );
    let chain = ["/usr/local/bin/notify me".to_string(), "--done".to_string()];
    let (digest, wrapper) = dure_app::codex_user_notify_wrapper_v1(&chain);
    let notify = home.join(format!("managed-codex-backend-user-notify-{digest}.sh"));
    assert_eq!(fs::read(&notify).unwrap(), wrapper);
    #[cfg(unix)]
    assert_eq!(mode(&notify), 0o700);
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(&notify).unwrap();
    assert_eq!(
        fs::read(codex_launcher(&source)).unwrap(),
        dure_app::codex_native_launcher_v1(&control_plane, &hmux_runtime, Some(&notify)).unwrap()
    );
}

#[test]
fn a_codex_config_the_backend_cannot_read_leaves_codex_out_and_claude_in() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let codex_home = owner_directory(&root.path().join(".codex"));
    fs::write(codex_home.join("config.toml"), "notify = \"one string\"\n").unwrap();
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

    for codex_config in [Ok(codex_home), Err("HOME is not set".to_string())] {
        assert_eq!(
            publish_at(
                &source,
                &control_plane,
                &hmux_runtime,
                codex_config,
                &mut LeftOutProviders::new()
            )
            .unwrap(),
            Published
        );
        assert!(source.inspect(&claude()).is_ok());
        // On Windows the driver hears Codex over its connection and leaves the
        // person's `notify` alone, so nothing needs to read that file.
        #[cfg(windows)]
        assert!(source.inspect(&codex()).is_ok());
        #[cfg(unix)]
        assert_eq!(source.inspect(&codex()), Err(Requirement::Provider));
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn an_earlier_backends_claude_only_document_gains_the_other_providers() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");
    publish(&source, &control_plane, &hmux_runtime).unwrap();
    // What a backend that published only Claude's left.
    let path = home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
    let mut document: ProviderRuntimeIntegrationsV1 =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    document
        .integrations
        .retain(|provider, _| *provider == claude());
    fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
    assert_eq!(source.inspect(&codex()), Err(Requirement::Provider));

    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    assert_eq!(
        codex_launcher(&source),
        home.join("managed-codex-backend-launch.sh")
    );
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        assert!(
            source
                .inspect(&ProviderIdV1::new(provider).unwrap())
                .is_ok(),
            "{provider}"
        );
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn a_hooks_directory_others_can_open_leaves_its_providers_out_and_claude_and_codex_in() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let hooks = home.join("managed-backend-hooks");
    fs::create_dir(&hooks).unwrap();
    crate::fixture_files::share_directory(&hooks);
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    assert!(source.inspect(&claude()).is_ok());
    assert!(source.inspect(&codex()).is_ok());
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        assert_eq!(
            source.inspect(&ProviderIdV1::new(provider).unwrap()),
            Err(Requirement::Provider),
            "{provider}"
        );
    }
    assert_eq!(fs::read_dir(&hooks).unwrap().count(), 0);
}

#[test]
fn a_channel_no_app_ran_for_gets_an_owner_only_directory() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let control_dir = home.join("channels").join(CHANNEL);
    let source = ChannelProviderRuntimeIntegrationSource::at(CHANNEL, control_dir.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");

    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Published
    );
    crate::fixture_files::assert_private_directory(&control_dir);
    assert!(source.inspect(&claude()).is_ok());
    let document: ProviderRuntimeIntegrationsV1 = serde_json::from_slice(
        &fs::read(control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap(),
    )
    .unwrap();
    assert_eq!(document.channel, CHANNEL);
}

#[test]
fn a_document_or_directory_that_fails_its_check_is_left_for_doctor_to_name() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let document = home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
    crate::private_record::write_bytes(&document, b"not a document").unwrap();
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", home.clone());
    let (control_plane, hmux_runtime) = installation(root.path(), "1.0.0");
    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Unavailable(Requirement::DocumentInvalid)
    );
    assert_eq!(fs::read(&document).unwrap(), b"not a document");
    assert!(!home.join("managed-claude-backend-hook.sh").exists());

    let shared = root.path().join("shared");
    fs::create_dir(&shared).unwrap();
    crate::fixture_files::share_directory(&shared);
    let source = ChannelProviderRuntimeIntegrationSource::at("stable", shared.clone());
    assert_eq!(
        publish(&source, &control_plane, &hmux_runtime).unwrap(),
        Unavailable(Requirement::Directory)
    );
    assert_eq!(fs::read_dir(&shared).unwrap().count(), 0);
}

#[test]
fn a_document_an_app_wrote_meanwhile_is_not_replaced() {
    let root = crate::fixture_files::private_root();
    let path = root.path().join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
    assert!(crate::private_record::create_bytes(&path, b"backend\n").unwrap());
    assert!(!crate::private_record::create_bytes(&path, b"later\n").unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"backend\n");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn a_refused_codex_start_names_the_config_and_what_is_wrong_with_it() {
    let root = tempfile::tempdir().unwrap();
    let installation = installation(root.path(), "1.0.0");
    let codex_home = owner_directory(&root.path().join(".codex"));
    let config = codex_home.join("config.toml");
    let home = owner_directory(&root.path().join("home"));
    let named = |problem| Some(("~/.codex/config.toml".to_string(), problem));

    for contents in [&b"notify = \"one string\"\n"[..], b"not = = toml", b"\xff"] {
        fs::write(&config, contents).unwrap();
        let (published, source) = started(&home, &installation, Ok(codex_home.clone()));
        assert_eq!(published.unwrap(), Published);
        assert_eq!(named_fault(&source, "codex"), named("invalid"));
        assert_eq!(source.refusal(&claude()), None);
    }

    // A directory in its place can't be read by anyone, root included.
    fs::remove_file(&config).unwrap();
    fs::create_dir(&config).unwrap();
    let (_, source) = started(&home, &installation, Ok(codex_home.clone()));
    assert_eq!(named_fault(&source, "codex"), named("unreadable"));

    // Without a home there is no file to name.
    let (_, source) = started(&home, &installation, Err("HOME is not set".into()));
    assert!(source.refusal(&codex()).is_some());
    assert_eq!(named_fault(&source, "codex"), None);

    // Once an app published, its document decides, not what the backend met.
    let (_, source) = started(&home, &installation, Ok(codex_home.clone()));
    app_publication(&home, &["claude"]);
    assert!(source.refusal(&codex()).is_some());
    assert_eq!(named_fault(&source, "codex"), None);

    // The next start after the fix publishes it.
    fs::remove_file(home.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1)).unwrap();
    fs::remove_dir(&config).unwrap();
    let (_, source) = started(&home, &installation, Ok(codex_home));
    assert_eq!(source.refusal(&codex()), None);
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn a_refused_start_names_the_file_of_the_backends_own_it_could_not_write() {
    // A directory in a file's place stops the write, for root too.
    for (blocked, refused, kept) in [
        (
            "managed-claude-backend-hook.sh",
            &["claude", "codex", "pi"][..],
            &[][..],
        ),
        (
            "managed-codex-backend-launch.sh",
            &["codex"],
            &["claude", "pi"],
        ),
        (
            "managed-backend-hooks/managed-pi-launch.sh",
            &["pi"],
            &["claude", "codex", "gemini"],
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let home = owner_directory(&root.path().join("home"));
        if let Some((directory, _)) = blocked.split_once('/') {
            owner_directory(&home.join(directory));
        }
        fs::create_dir(home.join(blocked)).unwrap();
        let (_, source) = started(
            &home,
            &installation(root.path(), "1.0.0"),
            no_codex_config(),
        );
        for provider in refused {
            assert_eq!(
                named_fault(&source, provider),
                Some((blocked.to_string(), "unwritable")),
                "{provider}"
            );
        }
        for provider in kept {
            let provider = ProviderIdV1::new(*provider).unwrap();
            assert_eq!(source.refusal(&provider), None, "{provider:?}");
        }
    }
}

#[test]
#[cfg_attr(
    windows,
    ignore = "only Claude's integration is published on Windows yet (#1954)"
)]
fn a_refused_start_names_a_hooks_directory_others_can_open() {
    let root = tempfile::tempdir().unwrap();
    let home = owner_directory(&root.path().join("home"));
    let hooks = home.join("managed-backend-hooks");
    fs::create_dir(&hooks).unwrap();
    crate::fixture_files::share_directory(&hooks);
    let (_, source) = started(
        &home,
        &installation(root.path(), "1.0.0"),
        no_codex_config(),
    );
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        assert_eq!(
            named_fault(&source, provider),
            Some(("managed-backend-hooks".to_string(), "unsafe")),
            "{provider}"
        );
    }
}
