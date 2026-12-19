use super::*;

const TOKEN: &str = "qa-token-value";

/// A provider's home and one account of it, launched as Dure launches them.
struct Account {
    home: tempfile::TempDir,
    provider: &'static str,
}

impl Account {
    fn new(provider: &'static str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let account = Self { home, provider };
        std::fs::create_dir_all(account.shared("")).unwrap();
        std::fs::create_dir_all(account.own("")).unwrap();
        account
    }

    /// A path in the provider's home.
    fn shared(&self, name: &str) -> PathBuf {
        let policy = reviewed_overlay_policy(self.provider).unwrap();
        self.home
            .path()
            .join(policy.canonical_directory_name)
            .join(name)
    }

    /// A path in the account's folder.
    fn own(&self, name: &str) -> PathBuf {
        let folder = format!(".dure/accounts/{}-work", self.provider);
        self.home.path().join(folder).join(name)
    }

    fn launch(&self) {
        self.launch_with(
            FaultInjection::default(),
            Some("/fixture/managed-codex-notify.sh"),
        )
        .unwrap();
    }

    /// A launch by the backend, which names no notify program.
    fn launch_without_notify(&self) {
        self.launch_with(FaultInjection::default(), None).unwrap();
    }

    fn launch_with(
        &self,
        fault: FaultInjection,
        notify: Option<&str>,
    ) -> Result<Option<Unrefreshed>, String> {
        prepare_reviewed_overlay(
            self.home.path(),
            &self.own(""),
            reviewed_overlay_policy(self.provider)?,
            fault,
            notify,
        )
    }

    /// Every file of the account's folder with its content.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        std::fs::read_dir(self.own(""))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| std::fs::symlink_metadata(path).unwrap().is_file())
            .map(|path| (path.clone(), std::fs::read(&path).unwrap()))
            .collect()
    }

    /// The kept copies of `name`, oldest first.
    fn kept(&self, name: &str) -> Vec<PathBuf> {
        let mut copies: Vec<_> = std::fs::read_dir(self.own(""))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let file = path.file_name().unwrap().to_str().unwrap();
                file.starts_with(&format!("{name}.kept-"))
            })
            .collect();
        copies.sort();
        copies
    }
}

/// Saves `added` to a TOML file as Codex does: what is there stays in place.
fn save(path: &Path, added: &str) {
    let mut content = std::fs::read_to_string(path).unwrap_or_default();
    content.push_str(added);
    std::fs::write(path, content).unwrap();
}

fn server() -> String {
    format!(
        "\n[mcp_servers.demo]\ncommand = 'true'\n\
         [mcp_servers.demo.env]\nDEMO_TOKEN = '{TOKEN}'\n"
    )
}

const PROJECT: &str = "\n[projects.'/fixture/project']\ntrust_level = 'trusted'\n";
const REFUSED_PROJECT: &str = "\n[projects.'/fixture/other']\ntrust_level = 'untrusted'\n";

#[test]
fn a_setting_added_in_the_account_is_kept_and_one_added_in_the_home_is_not() {
    for added in [
        server().as_str(),
        REFUSED_PROJECT,
        "\n[tui]\nanimations = false\n",
    ] {
        let account = Account::new("codex");
        let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();

        save(&shared, added);
        account.launch();
        assert!(account.kept("config.toml").is_empty(), "the account has it");

        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();
        assert!(account.kept("config.toml").is_empty(), "it was the home's");

        save(&own, added);
        let before = std::fs::read(&own).unwrap();
        save(&shared, "\n[features]\nfixture = true\n");
        account.launch();
        let kept = account.kept("config.toml");
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
    }
}

#[test]
fn a_setting_changed_in_the_account_is_kept_whatever_the_home_did_with_it() {
    let changes = [
        ("model = 'fixture'", "model = 'own'", "model = 'shared'"),
        ("= 'trusted'", "= 'untrusted'", "= 'ask'"),
        (TOKEN, "own-token-value", "shared-token-value"),
    ];
    let base = format!("model = 'fixture'\n{}{PROJECT}", server());
    for (from, own_value, shared_value) in changes {
        for home_changed_too in [false, true] {
            let account = Account::new("codex");
            let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
            std::fs::write(&shared, &base).unwrap();
            // Byte for byte the home's file, so the values can be replaced.
            account.launch_without_notify();
            std::fs::write(&own, base.replace(from, own_value)).unwrap();
            if home_changed_too {
                std::fs::write(&shared, base.replace(from, shared_value)).unwrap();
            }
            account.launch();
            let kept = account.kept("config.toml");
            assert_eq!(kept.len(), 1, "{own_value}");
            assert_eq!(
                std::fs::read_to_string(&kept[0]).unwrap(),
                base.replace(from, own_value)
            );
        }
        // Changed in the home only, or to the same value in both.
        for own_value in [from, shared_value] {
            let account = Account::new("codex");
            std::fs::write(account.shared("config.toml"), &base).unwrap();
            account.launch_without_notify();
            std::fs::write(account.own("config.toml"), base.replace(from, own_value)).unwrap();
            std::fs::write(
                account.shared("config.toml"),
                base.replace(from, shared_value),
            )
            .unwrap();
            account.launch();
            assert!(account.kept("config.toml").is_empty(), "{own_value}");
        }
    }
}

#[test]
fn ordinary_launches_keep_nothing() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    std::fs::write(account.shared("models_cache.json"), "{\"fetched\":1}").unwrap();
    for launch in 0..4 {
        account.launch();
        // What Codex saves at a launch by itself, and a hook the person trusted,
        // which the next launch carries over.
        save(
            &own,
            &format!(
                "\n[tui]\nscreen_reader_detection_done = true\n\
                 [tui.model_availability_nux]\nfixture = {launch}\n\
                 [notice.external_config_migration_prompts]\nhome_last_prompted_at = {launch}\n"
            ),
        );
        if launch == 0 {
            save(
                &own,
                "\n[hooks.state.'/fixture/hooks.json:stop:0:0']\nenabled = true\n",
            );
        }
        std::fs::write(
            account.own("models_cache.json"),
            format!("{{\"fetched\":{launch}}}"),
        )
        .unwrap();
        // The backend and the app name different notify programs.
        account.launch_without_notify();
    }
    assert!(account.kept("config.toml").is_empty());
    assert!(account.kept("models_cache.json").is_empty());
}

#[test]
fn removing_or_rearranging_settings_in_the_account_keeps_nothing() {
    let account = Account::new("codex");
    std::fs::write(
        account.shared("config.toml"),
        format!("model = 'fixture'\n{}{PROJECT}", server()),
    )
    .unwrap();
    account.launch();
    std::fs::write(
        account.own("config.toml"),
        format!("# mine\nmodel = \"fixture\"\n{PROJECT}"),
    )
    .unwrap();
    account.launch();
    assert!(account.kept("config.toml").is_empty());
}

#[test]
fn the_kept_copy_is_the_replaced_file_itself() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&own, &server());
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o640)).unwrap();
    let before = std::fs::metadata(&own).unwrap();

    account.launch();

    let kept = std::fs::metadata(&account.kept("config.toml")[0]).unwrap();
    assert_eq!(
        (kept.ino(), kept.uid(), kept.gid(), kept.mode()),
        (before.ino(), before.uid(), before.gid(), before.mode())
    );
    assert_eq!(kept.modified().unwrap(), before.modified().unwrap());
}

#[test]
fn a_loss_is_kept_once_and_only_the_last_few_copies_stay() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let lose = |model: usize| {
        std::fs::write(&own, format!("model = 'own-{model}'\n")).unwrap();
        account.launch();
    };
    for _ in 0..3 {
        lose(0);
    }
    assert_eq!(account.kept("config.toml").len(), 1, "the same loss again");

    // Files a person named alike are not Dure's to remove.
    let mine = account.own("config.toml.kept-mine");
    std::fs::write(&mine, "model = 'mine'\n").unwrap();
    for model in 1..8 {
        lose(model);
    }
    let kept: Vec<_> = account
        .kept("config.toml")
        .iter()
        .filter(|path| **path != mine)
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let expected: Vec<_> = (3..8)
        .map(|model| format!("model = 'own-{model}'\n"))
        .collect();
    assert_eq!(kept, expected);
    assert!(mine.exists());
}

/// A server added once, pushed back by other changes, then added and lost
/// again: the copy that has it counts as new.
#[test]
fn a_loss_that_comes_back_is_not_pushed_out_by_older_ones() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let lose = |added: &str| {
        save(&own, added);
        account.launch();
    };
    lose(&server());
    for setting in ["a", "b", "c", "d"] {
        lose(&format!("\n[features]\n{setting} = true\n"));
    }
    lose(&server());
    for setting in ["e", "f", "g", "h"] {
        lose(&format!("\n[features]\n{setting} = true\n"));
    }
    let with_the_server = |path: &PathBuf| std::fs::read_to_string(path).unwrap().contains(TOKEN);
    let kept = account.kept("config.toml");
    assert_eq!(kept.len(), 5);
    assert_eq!(kept.iter().filter(|path| with_the_server(path)).count(), 1);
    lose("\n[features]\ni = true\n");
    assert!(!account.kept("config.toml").iter().any(with_the_server));
}

/// A Chat that skips permissions has Codex trust its repository by itself, so
/// each new one would make a copy. A refusal is always a person's answer.
#[test]
fn a_project_codex_trusts_by_itself_makes_no_copy_and_a_refused_one_does() {
    for (project, copies) in [(PROJECT, 0), (REFUSED_PROJECT, 1)] {
        let account = Account::new("codex");
        std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
        account.launch();
        save(&account.own("config.toml"), project);
        account.launch();
        assert_eq!(account.kept("config.toml").len(), copies, "{project}");
    }
}

/// With and without a record, and with the person's own program behind it.
#[test]
fn dures_own_notify_program_is_never_a_loss() {
    for home_has_a_config in [false, true] {
        let account = Account::new("codex");
        let notify = "notify = ['/earlier/managed-codex-notify.sh', '/mine']\n";
        std::fs::write(account.own("config.toml"), notify).unwrap();
        if home_has_a_config {
            std::fs::write(account.shared("config.toml"), "notify = ['/mine']\n").unwrap();
        }
        account.launch();
        account.launch_without_notify();
        account.launch();
        assert!(account.kept("config.toml").is_empty());
    }
}

#[test]
fn the_first_launch_without_a_record_keeps_what_it_cannot_tell_apart() {
    for (own, copies) in [("model = 'fixture'\n", 0), ("model = 'earlier'\n", 1)] {
        let account = Account::new("codex");
        std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
        std::fs::write(account.own("config.toml"), own).unwrap();
        account.launch();
        assert_eq!(account.kept("config.toml").len(), copies, "{own}");
        std::fs::write(account.shared("config.toml"), "model = 'next'\n").unwrap();
        account.launch();
        assert_eq!(account.kept("config.toml").len(), copies, "{own}");
    }
}

#[test]
fn settings_saved_while_the_home_has_no_file_stay_the_accounts_own() {
    for (provider, name, own, shared) in [
        (
            "codex",
            "config.toml",
            "model = 'own'\n",
            "model = 'home'\n",
        ),
        ("claude", "settings.json", r#"{"a":1}"#, r#"{"a":2}"#),
    ] {
        let account = Account::new(provider);
        std::fs::write(account.own(name), own).unwrap();
        account.launch();
        account.launch();
        std::fs::write(account.shared(name), shared).unwrap();
        account.launch();
        assert_eq!(account.kept(name).len(), 1, "{provider}");
    }
}

/// The account keeps the last values while the home has no file. They are
/// still the home's, so their going later is no loss.
#[test]
fn settings_from_the_home_stay_its_own_while_it_has_no_file() {
    let account = Account::new("codex");
    let shared = account.shared("config.toml");
    std::fs::write(&shared, "model = 'fixture'\n").unwrap();
    account.launch();
    std::fs::remove_file(&shared).unwrap();
    account.launch();
    account.launch();
    std::fs::write(&shared, "model = 'next'\n").unwrap();
    account.launch();
    assert!(account.kept("config.toml").is_empty());
}

#[test]
fn every_settings_file_of_both_providers_is_kept() {
    for (provider, name, shared, own) in [
        (
            "codex",
            "hooks.json",
            r#"{"hooks":{}}"#,
            r#"{"hooks":{"Stop":[]}}"#,
        ),
        ("claude", "CLAUDE.md", "Be brief.\n", "Be thorough.\n"),
        (
            "claude",
            "settings.json",
            r#"{"theme":"dark"}"#,
            r#"{"theme":"dark","enabledPlugins":{"demo@fixture":true}}"#,
        ),
        (
            "claude",
            "settings.local.json",
            r#"{"permissions":{"allow":["Read"]}}"#,
            r#"{"permissions":{"allow":["Read","Edit"]}}"#,
        ),
    ] {
        let account = Account::new(provider);
        std::fs::write(account.shared(name), shared).unwrap();
        account.launch();
        std::fs::write(account.own(name), own).unwrap();
        account.launch();
        let kept = account.kept(name);
        assert_eq!(kept.len(), 1, "{name}");
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), own);
        assert_eq!(std::fs::read_to_string(account.own(name)).unwrap(), shared);
    }
}

#[test]
fn every_settings_file_is_one_a_launch_writes() {
    for provider in ["codex", "claude"] {
        let policy = reviewed_overlay_policy(provider).unwrap();
        for file in policy.settings_files {
            assert!(policy.spawn_sync_files.contains(&file.name));
        }
    }
}

#[test]
fn a_file_that_does_not_parse_is_kept_whole() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let broken = format!("{}\nmodel = [broken", server());
    std::fs::write(account.own("config.toml"), &broken).unwrap();
    account.launch();
    let kept = account.kept("config.toml");
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), broken);
}

#[test]
fn a_file_dure_cannot_read_is_kept_and_does_not_stop_the_launch() {
    let account = Account::new("claude");
    let own = account.own("settings.json");
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    std::fs::write(&own, r#"{"a":2}"#).unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o000)).unwrap();
    account.launch();
    assert_eq!(account.kept("settings.json").len(), 1);
    assert_eq!(std::fs::read_to_string(&own).unwrap(), r#"{"a":1}"#);
}

/// Writes the account's `config.toml` as a launch does, up to the point where
/// another session of the account can save to it. The folders are the home's
/// and the account's.
fn write_config<'a>(
    account: &Account,
    [shared, folder]: [&'a Path; 2],
) -> (OverlayTransaction, SettingsKeeper<'a>) {
    let mut transaction = OverlayTransaction::default();
    let files = kept_settings::CODEX_FILES;
    let mut keeper = SettingsKeeper::open(files, folder, shared, DiskFault::default());
    let replaced = sync_codex_overlay_config(
        account.home.path(),
        folder,
        None,
        &mut transaction,
        &mut keeper,
        &mut FaultInjection::default(),
    );
    assert!(replaced.unwrap());
    (transaction, keeper)
}

/// The record must not take a setting another session saves right after the
/// write for the home's.
#[test]
fn a_setting_another_session_saves_during_a_launch_stays_the_accounts_own() {
    let account = Account::new("codex");
    let folders = [account.shared(""), account.own("")];
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
    save(&account.own("config.toml"), &server());
    transaction.commit().unwrap();
    keeper.finish();

    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

/// The copy has its own name before the file is replaced, so neither a crash
/// nor another session's save can leave the person without it.
#[test]
fn the_copy_is_there_before_the_file_is_replaced_and_stays_when_it_cannot_go_back() {
    for saved_by_another in [false, true] {
        let account = Account::new("codex");
        let folders = [account.shared(""), account.own("")];
        let own = account.own("config.toml");
        std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
        account.launch_without_notify();
        save(&own, &server());
        let before = std::fs::read(&own).unwrap();
        let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
        if saved_by_another {
            save(&own, "\n[tui]\nanimations = false\n");
            drop(transaction);
            keeper.undo();
        } else {
            // The process ends here.
            std::mem::forget(transaction);
        }
        let kept = account.kept("config.toml");
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
    }
}

#[test]
fn a_launch_that_fails_leaves_the_account_as_it_was() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&own, &server());
    let before = account.files();
    let refusal = account
        .launch_with(FaultInjection::after(Some(1)), None)
        .unwrap_err();
    assert!(!refusal.contains(TOKEN) && !refusal.contains("kept"));
    assert_eq!(account.files(), before);
    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

#[test]
fn the_record_names_no_setting_and_holds_no_value() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), server()).unwrap();
    account.launch();
    let path = account.own(kept_settings::RECORD_FILE);
    let record = std::fs::read_to_string(&path).unwrap();
    for secret in [TOKEN, "DEMO_TOKEN", "demo", "mcp_servers"] {
        assert!(!record.contains(secret));
    }
    let metadata = std::fs::metadata(&path).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    account.launch();
    assert_eq!(
        FileGeneration::from(&std::fs::metadata(&path).unwrap()),
        FileGeneration::from(&metadata),
        "an unchanged record is not written again"
    );
}

#[test]
fn a_damaged_record_keeps_more_and_never_stops_a_launch() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    std::fs::write(account.own(kept_settings::RECORD_FILE), "not a record").unwrap();
    std::fs::write(account.shared("config.toml"), "model = 'next'\n").unwrap();
    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

/// With an unchanged home an account misses nothing. The person's files stay as
/// they were, byte for byte, and the launch goes on.
#[test]
fn a_launch_starts_with_the_accounts_files_when_they_cannot_be_written_or_kept() {
    for (provider, name, shared, own) in [
        (
            "codex",
            "config.toml",
            "model = 'home'\n",
            "model = 'own'\n",
        ),
        ("claude", "settings.json", r#"{"a":1}"#, r#"{"a":2}"#),
    ] {
        for step in [
            WriteStep::Stage,
            WriteStep::Backup,
            WriteStep::Publish,
            WriteStep::Keep,
        ] {
            let account = Account::new(provider);
            // Written before the settings, so they have to be put back too.
            std::fs::write(account.shared(".personality_migration"), "v1").unwrap();
            std::fs::write(account.shared("CLAUDE.md"), "Be brief.\n").unwrap();
            std::fs::write(account.shared(name), shared).unwrap();
            account.launch();
            std::fs::write(account.own(name), own).unwrap();
            std::fs::write(account.shared(".personality_migration"), "v2").unwrap();
            std::fs::write(account.own("CLAUDE.md"), "Be thorough.\n").unwrap();
            let before = account.files();

            let refused = FaultInjection {
                disk: DiskFault(Some(step)),
                ..FaultInjection::default()
            };
            let code = Some(libc::ENOSPC);
            assert_eq!(
                account.launch_with(refused, None).unwrap(),
                Some(Unrefreshed { step, code })
            );
            assert_eq!(account.files(), before, "{provider} {step:?}");

            // Once there is room, the files are written and the old one kept.
            account.launch();
            assert_eq!(account.kept(name).len(), 1, "{provider} {step:?}");
        }
    }
}

/// What changed in the home may be a limit, so an account that can't be given
/// it doesn't start, nor one of which nobody knows what it was given.
#[test]
fn an_account_that_cannot_get_what_changed_in_the_home_does_not_start() {
    enum Change {
        Home(&'static str),
        /// The account's record, none when it is gone.
        Record(Option<&'static str>),
    }
    let damaged = Change::Record(Some("not a record"));
    for (provider, name, shared, changes) in [
        (
            "codex",
            "config.toml",
            "model = 'home'\n[projects.'/fixture']\ntrust_level = 'trusted'\n",
            vec![
                Change::Home(
                    "model = 'home'\nsandbox_mode = 'read-only'\n[projects.'/fixture']\ntrust_level = 'trusted'\n",
                ),
                Change::Home("[projects.'/fixture']\ntrust_level = 'trusted'\n"),
                // Dure doesn't count losing this as a person's loss.
                Change::Home("model = 'home'\n"),
                Change::Record(None),
                damaged,
            ],
        ),
        (
            "claude",
            "settings.json",
            r#"{"permissions":{"allow":["Read"]}}"#,
            vec![
                Change::Home(r#"{"permissions":{"allow":["Read"],"deny":["Bash"]}}"#),
                Change::Home(r#"{"permissions":{}}"#),
                Change::Record(None),
                Change::Record(Some("{}")),
            ],
        ),
    ] {
        for change in changes {
            let account = Account::new(provider);
            let record = account.own(kept_settings::RECORD_FILE);
            std::fs::write(account.shared(name), shared).unwrap();
            account.launch();
            let (what, home) = match change {
                Change::Home(content) => (content, content),
                Change::Record(None) => {
                    std::fs::remove_file(&record).unwrap();
                    ("no record", shared)
                }
                Change::Record(Some(content)) => {
                    std::fs::write(&record, content).unwrap();
                    (content, shared)
                }
            };
            std::fs::write(account.shared(name), home).unwrap();
            // Something to write, whatever the home has.
            std::fs::set_permissions(account.own(name), std::fs::Permissions::from_mode(0o640))
                .unwrap();
            let files = || {
                let mut files = account.files();
                files.remove(&record);
                files
            };
            let before = files();
            let fault = FaultInjection {
                disk: DiskFault(Some(WriteStep::Stage)),
                ..FaultInjection::default()
            };
            let refusal = account.launch_with(fault, None).unwrap_err();
            assert!(
                refusal.starts_with("credential_overlay_unwritable: write the new file: ")
                    && refusal.contains("may have changed"),
                "{what}: {refusal}"
            );
            assert_eq!(files(), before, "{what}");

            account.launch_without_notify();
            let launched = std::fs::read_to_string(account.own(name)).unwrap();
            assert_eq!(launched, home, "{what}");
        }
    }
}

/// A refused launch takes nothing from what Dure knows: once the home is as it
/// was, the account starts with its files again.
#[test]
fn an_account_starts_again_once_the_home_is_as_it_was() {
    let account = Account::new("codex");
    let shared = account.shared("config.toml");
    std::fs::write(&shared, "model = 'home'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), &server());
    let launch = || {
        let fault = FaultInjection {
            disk: DiskFault(Some(WriteStep::Publish)),
            ..FaultInjection::default()
        };
        account.launch_with(fault, None)
    };
    std::fs::write(&shared, "model = 'next'\n").unwrap();
    assert!(launch().is_err());
    std::fs::write(&shared, "model = 'home'\n").unwrap();
    assert!(launch().unwrap().is_some());
}

/// The record must not take a home that changed during a launch for what was
/// written.
#[test]
fn a_home_that_changes_during_a_launch_is_not_the_one_written() {
    let account = Account::new("codex");
    let folders = [account.shared(""), account.own("")];
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
    std::fs::write(
        account.shared("config.toml"),
        "sandbox_mode = 'read-only'\n",
    )
    .unwrap();
    transaction.commit().unwrap();
    keeper.finish();

    let fault = FaultInjection {
        disk: DiskFault(Some(WriteStep::Stage)),
        ..FaultInjection::default()
    };
    assert!(account.launch_with(fault, None).is_err());
}

#[test]
fn a_folder_that_cannot_be_written_refuses_the_refresh_and_changes_nothing() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    account.launch();
    std::fs::write(account.own("config.toml"), "model = 'own'\n").unwrap();
    let before = account.files();
    let folder = account.own("");
    // A launch opens the folder's own mode again, so only its refresh runs here.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = refresh_spawn_files(
        account.home.path(),
        &account.shared(""),
        &folder,
        reviewed_overlay_policy("codex").unwrap(),
        None,
        &mut FaultInjection::default(),
    );
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(
        refused.unwrap_err(),
        WriteFailure::Disk { step: WriteStep::Stage, error } if error.raw_os_error() == Some(libc::EACCES)
    ));
    assert_eq!(account.files(), before);
}

/// Without one of the home's settings files the account would start without
/// the person's own rules.
#[test]
fn an_account_that_lacks_a_settings_file_of_the_home_does_not_start_without_it() {
    let account = Account::new("claude");
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    std::fs::remove_file(account.own("settings.json")).unwrap();
    let fault = FaultInjection {
        disk: DiskFault(Some(WriteStep::Stage)),
        ..FaultInjection::default()
    };
    let refusal = account.launch_with(fault, None).unwrap_err();
    assert!(
        refusal.starts_with("credential_overlay_unwritable: write the new file: "),
        "{refusal}"
    );
}

/// A link or a folder in a file's place is refused today, and a full disk must
/// not let it through: the write fails before the file is looked at.
#[test]
fn a_file_dure_would_not_trust_refuses_the_launch_on_a_full_disk_too() {
    for step in [None, Some(WriteStep::Stage)] {
        for provider in ["codex", "claude"] {
            let policy = reviewed_overlay_policy(provider).unwrap();
            for file in policy.settings_files {
                let account = Account::new(provider);
                for name in policy.spawn_sync_files {
                    std::fs::write(account.shared(name), "{}").unwrap();
                }
                account.launch();
                let own = account.own(file.name);
                std::fs::rename(&own, account.own("elsewhere")).unwrap();
                std::os::unix::fs::symlink(account.own("elsewhere"), &own).unwrap();
                let fault = FaultInjection {
                    disk: DiskFault(step),
                    ..FaultInjection::default()
                };
                let refused = account.launch_with(fault, None);
                assert!(refused.is_err(), "{provider} {} {step:?}", file.name);
            }
        }
    }
}

#[test]
fn dure_says_once_that_an_account_started_with_its_old_files() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    let own = account.own("config.toml");
    let change = |model: &str| std::fs::write(&own, format!("model = '{model}'\n")).unwrap();
    let refused = || {
        let fault = FaultInjection {
            disk: DiskFault(Some(WriteStep::Publish)),
            ..FaultInjection::default()
        };
        account.launch_with(fault, None).unwrap()
    };
    account.launch();
    change("first");
    assert!(refused().is_some());
    assert!(refused().is_none());
    account.launch();
    change("second");
    assert!(refused().is_some());
}

/// The next launch then keeps more, instead of trusting an old record.
#[test]
fn a_record_that_cannot_be_saved_is_removed_and_stops_nothing() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    account.launch();
    let record = account.own(kept_settings::RECORD_FILE);
    let elsewhere = account.own("elsewhere");
    std::fs::rename(&record, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &record).unwrap();
    // Nothing has to be written but the record.
    account.launch();
    assert!(std::fs::symlink_metadata(&record).is_err());
    assert!(elsewhere.exists());
}

#[test]
fn launches_at_the_same_time_keep_one_copy() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), &server());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| account.launch());
        }
    });
    assert_eq!(account.kept("config.toml").len(), 1);
}
