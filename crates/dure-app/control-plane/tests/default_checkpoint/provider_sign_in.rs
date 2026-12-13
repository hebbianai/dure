use super::*;

/// Codex's device sign-in as it prints without a terminal. It records the
/// folder it signs in to, and finishes once the person has entered the code,
/// which a test stands in for by creating `entered`.
fn write_codex_sign_in(root: &Path) {
    let record = root.display();
    write_fixture_executable(
        root.join(FIXTURE_PROVIDER_DIRECTORY).join("codex"),
        format!(
            r#"#!/bin/sh
[ "$1 $2" = "login --device-auth" ] || exit 97
printf '%s\n' "$CODEX_HOME" > '{record}/codex-home'
printf '1. Open this link in your browser and sign in to your account\n   \033[94mhttps://auth.openai.com/codex/device\033[0m\n\n2. Enter this one-time code \033[90m(expires in 15 minutes)\033[0m\n   \033[94mZML1-2ZVMR\033[0m\n'
while [ ! -e '{record}/entered' ]; do sleep 0.05; done
echo 'Successfully logged in'
"#
        ),
    );
}

/// Claude Code's sign-in on a host without a browser: it prints its page and
/// reads the code that page shows.
fn write_claude_sign_in(root: &Path) {
    write_fixture_executable(
        root.join(FIXTURE_PROVIDER_DIRECTORY).join("claude"),
        r#"#!/bin/sh
[ "$1 $2" = "auth login" ] || exit 97
printf 'If the browser didn'"'"'t open, visit:\nhttps://claude.ai/oauth/authorize?z-test\nPaste code here if prompted > '
read -r code
[ "$code" = "abc#def" ] && { echo 'Login successful.'; exit 0; }
echo "Couldn't log in: That code wasn't accepted." >&2
exit 1
"#,
    );
}

/// `dure accounts add` in the background, with its JSON lines.
struct Adding {
    child: Child,
    lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Adding {
    fn start(root: &Path, hmux: &Path, provider: &str, name: &str) -> Self {
        let mut child = cli_command(
            root,
            hmux,
            &[
                "accounts",
                "add",
                provider,
                "--name",
                name,
                "--backend",
                "local",
                "--json",
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Self { child, lines }
    }

    fn next(&mut self) -> Value {
        serde_json::from_str(&self.lines.next().unwrap().unwrap()).unwrap()
    }

    /// How the command ended, and its last line.
    fn finish(mut self) -> (bool, Value) {
        let last = self.lines.by_ref().map(Result::unwrap).last().unwrap();
        (
            self.child.wait().unwrap().success(),
            serde_json::from_str(&last).unwrap(),
        )
    }
}

fn last_json_line(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

/// #1803: the backend signs a provider in on its own host. Only the page and
/// the codes reach the client, a code the page shows comes back from another
/// command, and the folder is registered once the provider signed in.
#[test]
fn accounts_add_signs_a_provider_in_on_the_backend_host_and_registers_its_folder() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-sign-in-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let hmux = write_session_query_fixture(root);
    write_codex_sign_in(root);
    write_claude_sign_in(root);
    assert!(
        output_with_recovery(&mut cli_command(
            root,
            &hmux,
            &["profiles", "list", "--json"]
        ))
        .status
        .success()
    );
    let descriptor = read_descriptor(root);

    // Codex: the page and its code come back while the provider waits.
    let mut codex = Adding::start(root, &hmux, "codex", "work");
    let waiting = codex.next();
    assert_eq!(waiting["kind"], "dure.accounts.add", "{waiting}");
    assert_eq!(waiting["stage"], "waiting_for_person");
    assert_eq!(waiting["accountId"], "codex-work");
    assert_eq!(waiting["url"], "https://auth.openai.com/codex/device");
    assert_eq!(waiting["code"], "ZML1-2ZVMR");
    assert_eq!(waiting["asksForCode"], false);
    assert!(waiting["expiresAt"].as_str().unwrap().ends_with('Z'));
    // The backend made the folder closed to others, and the provider signs in
    // there.
    let folder = root.join("accounts/codex-work");
    assert_eq!(
        fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::canonicalize(fs::read_to_string(root.join("codex-home")).unwrap().trim()).unwrap(),
        fs::canonicalize(&folder).unwrap()
    );
    fs::write(root.join("entered"), b"").unwrap();
    let (succeeded, signed_in) = codex.finish();
    assert!(succeeded, "{signed_in}");
    assert_eq!(signed_in["stage"], "signed_in");
    assert_eq!(signed_in["accountId"], "codex-work");
    assert_eq!(signed_in["newlyRegistered"], true);
    assert_eq!(signed_in["account"]["referenceId"], "codex-work");

    // Claude: the code its page shows comes back from another command.
    let mut claude = Adding::start(root, &hmux, "claude", "work");
    let waiting = claude.next();
    assert_eq!(waiting["url"], "https://claude.ai/oauth/authorize?z-test");
    assert_eq!(waiting["asksForCode"], true);
    assert_eq!(
        waiting["answerCommand"],
        "dure accounts add claude --name work --code CODE --backend local"
    );
    let answered = command(
        root,
        &hmux,
        &[
            "accounts",
            "add",
            "claude",
            "--name",
            "work",
            "--code",
            "abc#def",
            "--backend",
            "local",
            "--json",
        ],
    );
    assert!(answered.status.success(), "{answered:?}");
    assert_eq!(last_json_line(&answered)["accountId"], "claude-work");
    let (succeeded, signed_in) = claude.finish();
    assert!(succeeded, "{signed_in}");
    assert_eq!(signed_in["stage"], "signed_in");

    // A code the provider does not take ends the sign-in with its reason.
    let mut refused = Adding::start(root, &hmux, "claude", "other");
    refused.next();
    let answered = command(
        root,
        &hmux,
        &[
            "accounts",
            "add",
            "claude",
            "--name",
            "other",
            "--code",
            "wrong#code",
            "--backend",
            "local",
            "--json",
        ],
    );
    assert!(!answered.status.success());
    let error = last_json_line(&answered)["error"].clone();
    assert_eq!(error["code"], "provider_sign_in_refused", "{error}");
    assert_eq!(
        error["message"],
        "Couldn't log in: That code wasn't accepted."
    );
    let (succeeded, _) = refused.finish();
    assert!(!succeeded);

    // Both signed-in folders are registered; the refused one is not.
    let listed = command(
        root,
        &hmux,
        &["accounts", "list", "--backend", "local", "--json"],
    );
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let registered = |provider: &str| -> Vec<Value> {
        listed["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|listing| listing["providerId"] == provider)
            .unwrap()["registeredAccounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|account| account["referenceId"].clone())
            .collect()
    };
    assert_eq!(registered("codex"), vec![json!("codex-work")]);
    assert_eq!(registered("claude"), vec![json!("claude-work")]);

    stop_owned_service(root, &descriptor);
}
