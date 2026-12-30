//! The person's answer about a server's folder counts only with the signature of
//! the app whose key is on that server (`signed_folder_trust`).

use dure_phone_hub::signed_answers::{
    KEY_FILE, TrustedFolder, folder_take_back_bytes, folder_trust_bytes, project_trust_bytes,
    signed_bytes,
};
use ring::signature::{Ed25519KeyPair, KeyPair as _};

use super::*;
#[cfg(unix)]
use crate::owner_write_access::AccountDirectory;
#[cfg(unix)]
use crate::signed_folder_trust::give_by;
use crate::signed_folder_trust::{GIVE, GIVE_PROJECTS, GIVEN, TAKE_BACK, UNTRUSTED_PROJECTS};

const MINUTE: u64 = 60_000;

fn now() -> u64 {
    u64::try_from(crate::now_ms().unwrap()).unwrap()
}

/// `bytes` as the app with the key of `seed` signs them.
fn sealed(seed: u8, bytes: &[u8], at_ms: u64) -> Value {
    let key = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
    json!({
        "atMs": at_ms,
        "key": hex(key.public_key().as_ref()),
        "signature": hex(key.sign(bytes).as_ref()),
    })
}

/// The app with the key of `seed` puts its key there, as it does over SSH.
fn put_key(state: &ServiceState, seed: u8) {
    let key = sealed(seed, b"", 0)["key"].clone();
    crate::private_record::write(&state.home.join(KEY_FILE), &json!({ "key": key })).unwrap();
}

fn body(operation_id: &Value, folder: &str, signed: Value) -> Value {
    json!({
        "schemaVersion": 1,
        "operationId": operation_id,
        "folder": folder,
        "providerId": "claude",
        "account": null,
        "signed": signed,
    })
}

fn claudes(folder: &str) -> TrustedFolder<'_> {
    TrustedFolder {
        folder,
        provider: "claude",
        account: None,
    }
}

/// Trust, signed for this server and `folder`.
fn trust(state: &ServiceState, seed: u8, operation: &Value, folder: &str, at_ms: u64) -> Value {
    let start = operation.as_str().unwrap();
    let bytes = folder_trust_bytes(&state.scope_id, start, &claudes(folder), at_ms);
    body(operation, folder, sealed(seed, &bytes, at_ms))
}

fn take_back(state: &ServiceState, folder: &str, given_at_ms: u64, at_ms: u64) -> Value {
    take_back_by(state, 1, folder, given_at_ms, at_ms)
}

/// Take back, signed by the app with the key of `seed`.
fn take_back_by(
    state: &ServiceState,
    seed: u8,
    folder: &str,
    given_at_ms: u64,
    at_ms: u64,
) -> Value {
    let bytes = folder_take_back_bytes(&state.scope_id, &claudes(folder), given_at_ms, at_ms);
    let mut body = body(&json!(""), folder, sealed(seed, &bytes, at_ms));
    body.as_object_mut().unwrap().remove("operationId");
    body["givenAtMs"] = json!(given_at_ms);
    body
}

async fn refusal(state: &ServiceState, operation: &str, body: Value) -> String {
    call(state, operation, body)
        .await
        .expect_err("refused")
        .code
}

/// A backend with Claude's own record, and its key folder.
async fn server() -> Untrusting {
    let mut on = untrusting().await;
    with_claudes_record(&mut on);
    on.state.home = dunce::canonicalize(on._root.path()).unwrap();
    on
}

#[cfg(unix)]
#[tokio::test]
async fn one_signed_codex_answer_starts_both_logins_in_their_own_profiles() {
    let mut on = server().await;
    on.state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        on._root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    put_key(state, 1);
    fs::create_dir_all(state.home.join(".codex")).unwrap();
    fs::write(state.home.join(".codex/config.toml"), "# mine\n").unwrap();
    for name in ["work", "spare"] {
        let directory = format!("codex-{name}");
        let root = state.home.join("accounts").join(&directory);
        dure_private_files::create_private_folders(&root).unwrap();
        fs::write(root.join("config.toml"), "# my login\n").unwrap();
        let register = serde_json::from_value(json!({
            "schemaVersion": 1, "providerId": "codex", "referenceId": name,
            "profileDirectoryName": directory,
        }))
        .unwrap();
        let login = state.credential_profiles.register(register).await.unwrap();
        let mut request = note(name, json!({"kind":"folder","path":on.folder}));
        request["executionProfile"] = json!(AgentExecutionProfileV1::CredentialReference {
            reference_id: login.reference_id,
            credential_generation: Some(login.credential_generation),
        });
        *on.launcher.outcomes.lock().unwrap() = [LaunchOutcome::Succeed].into();
        let started = start(state, request).await.unwrap();
        let launched = if name == "work" {
            assert_eq!(
                started["receipt"]["recovery"]["error_code"], WAITING,
                "{started}"
            );
            let question = questions(state).await.remove(0);
            assert_eq!(question.get("account"), Some(&Value::Null));
            assert_eq!(question["accountGone"], false);
            let operation = &question["operationId"];
            let at = now();
            let shared = TrustedFolder {
                provider: "codex",
                folder: &on.folder,
                account: None,
            };
            let bytes =
                folder_trust_bytes(&state.scope_id, operation.as_str().unwrap(), &shared, at);
            let mut answer = body(operation, &on.folder, sealed(1, &bytes, at));
            answer["providerId"] = json!("codex");
            call(state, GIVE, answer).await.unwrap();
            // Until it goes on it is the same question, so Trust can be
            // pressed again when going on failed.
            let again = questions(state).await.remove(0);
            assert_eq!(again.get("account"), Some(&Value::Null));
            settle(state, &question, "go_on").await.unwrap()
        } else {
            started
        };
        assert_eq!(launched["receipt"]["state"], "succeeded", "{launched}");
        assert!(questions(state).await.is_empty());
        let launches = on.launcher.provider_state_environments();
        assert_eq!(
            launches.last().unwrap().values()["CODEX_HOME"],
            root.to_str().unwrap()
        );
    }
}

#[tokio::test]
async fn another_app_takes_a_trust_back_only_once_its_key_is_there() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    put_key(state, 1);
    let at = now();
    let given = trust(state, 1, &question["operationId"], &on.folder, at);
    call(state, GIVE, given).await.unwrap();

    // The person hasn't confirmed that this app replaces the other.
    let back = take_back_by(state, 2, &on.folder, at, at + 1);
    assert_eq!(
        refusal(state, TAKE_BACK, back.clone()).await,
        "folder_trust_other_app"
    );
    assert_eq!(trusted(&on), [on.folder.as_str()]);

    put_key(state, 2);
    call(state, TAKE_BACK, back).await.unwrap();
    assert!(trusted(&on).is_empty());
}

#[tokio::test]
async fn the_apps_signature_trusts_the_folder_a_start_waits_for_once() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    let operation = &question["operationId"];
    put_key(state, 1);

    let at = now();
    let given = trust(state, 1, operation, &on.folder, at);
    call(state, GIVE, given.clone()).await.unwrap();
    assert_eq!(trusted(&on), [on.folder.as_str()]);
    // Nothing started by that: going on reads the provider's record.
    assert!(on.launcher.requests().is_empty());

    // The person took it back before the start went on. The answer they gave
    // before that doesn't count again, and neither does an earlier one.
    let list = json!({ "schemaVersion": 1 });
    let listed = call(state, GIVEN, list.clone()).await.unwrap();
    assert_eq!(listed["grants"][0]["folder"], json!(on.folder));
    assert_eq!(listed["grants"][0]["atMs"], json!(at));
    let back = take_back(state, &on.folder, at, at + 1);
    call(state, TAKE_BACK, back.clone()).await.unwrap();
    assert!(trusted(&on).is_empty());
    let listed = call(state, GIVEN, list).await.unwrap();
    assert_eq!(listed["grants"], json!([]));
    assert_eq!(
        refusal(state, GIVE, given).await,
        "folder_trust_answer_used"
    );
    let earlier = trust(state, 1, operation, &on.folder, at - 1);
    assert_eq!(
        refusal(state, GIVE, earlier).await,
        "folder_trust_answer_used"
    );
    assert_eq!(
        refusal(state, TAKE_BACK, back).await,
        "folder_trust_answer_used"
    );
    assert!(trusted(&on).is_empty());

    let again = trust(state, 1, operation, &on.folder, at + 2);
    call(state, GIVE, again).await.unwrap();
    settle(state, &question, "go_on").await.unwrap();
    assert_eq!(on.launcher.requests().len(), 1);
    assert!(questions(state).await.is_empty());

    // The start is over, so nobody waits for this any more.
    let late = trust(state, 1, operation, &on.folder, at + 3);
    assert_eq!(refusal(state, GIVE, late).await, "folder_trust_not_asked");
}

#[tokio::test]
async fn no_other_answer_trusts_anything() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    start(state, claude("held", &on.folder)).await.unwrap();
    let operation = &questions(state).await[0]["operationId"].clone();
    let record = on._root.path().join(".claude.json");
    let before = fs::read(&record).unwrap();
    let at = now();
    let right = trust(state, 1, operation, &on.folder, at);

    let no_key = refusal(state, GIVE, right.clone()).await;
    assert_eq!(no_key, "folder_trust_no_key");
    assert!(!state.home.join(KEY_FILE).exists());
    put_key(state, 1);

    let start_id = operation.as_str().unwrap();
    let folder = claudes(&on.folder);
    let signed_as = |bytes: Vec<u8>| body(operation, &on.folder, sealed(1, &bytes, at));
    let elsewhere = dunce::canonicalize(on._root.path())
        .unwrap()
        .join("elsewhere");
    let elsewhere = elsewhere.to_str().unwrap();
    let mut renamed = right.clone();
    renamed["folder"] = json!(elsewhere);
    let mut unsigned = right.clone();
    unsigned["signed"]["atMs"] = json!(at + 1);
    let mut other_account = right.clone();
    other_account["account"] = json!("claude-work");
    for (why, body, code) in [
        (
            "another app's key",
            trust(state, 2, operation, &on.folder, at),
            "folder_trust_other_app",
        ),
        (
            "an answer about a phone",
            signed_as(signed_bytes(&state.scope_id, start_id, true, at)),
            "folder_trust_not_signed",
        ),
        (
            "an answer that takes back",
            signed_as(folder_take_back_bytes(&state.scope_id, &folder, at, at)),
            "folder_trust_not_signed",
        ),
        (
            "an answer for another server",
            signed_as(folder_trust_bytes("another", start_id, &folder, at)),
            "folder_trust_not_signed",
        ),
        (
            "an answer for another start",
            signed_as(folder_trust_bytes(&state.scope_id, "another", &folder, at)),
            "folder_trust_not_signed",
        ),
        (
            "another folder than signed",
            renamed,
            "folder_trust_not_signed",
        ),
        (
            "another account than signed",
            other_account,
            "folder_trust_not_signed",
        ),
        (
            "another time than signed",
            unsigned,
            "folder_trust_not_signed",
        ),
        (
            "an old answer",
            trust(state, 1, operation, &on.folder, at - 6 * MINUTE),
            "folder_trust_answer_expired",
        ),
        (
            "an answer from later",
            trust(state, 1, operation, &on.folder, at + 6 * MINUTE),
            "folder_trust_answer_expired",
        ),
        (
            "a folder no start waits for",
            trust(state, 1, operation, elsewhere, at),
            "folder_trust_not_asked",
        ),
        (
            "a start that isn't there",
            trust(state, 1, &json!("operation-none"), &on.folder, at),
            "folder_trust_not_asked",
        ),
    ] {
        assert_eq!(refusal(state, GIVE, body).await, code, "{why}");
    }
    let never = take_back(state, &on.folder, at, at);
    assert_eq!(
        refusal(state, TAKE_BACK, never).await,
        "folder_trust_not_given"
    );
    assert_eq!(fs::read(&record).unwrap(), before);
    assert!(on.launcher.requests().is_empty());

    // None of them used up the right one.
    call(state, GIVE, right).await.unwrap();
    assert_eq!(trusted(&on), [on.folder.as_str()]);
}

/// The answer names the start, so one that ended takes none, also when the same
/// folder is asked about again.
#[tokio::test]
async fn an_answer_does_not_pass_to_the_next_start() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    put_key(state, 1);
    start(state, claude("first", &on.folder)).await.unwrap();
    let first = questions(state).await.remove(0);
    let answer = trust(state, 1, &first["operationId"], &on.folder, now());
    settle(state, &first, "end").await.unwrap();
    start(state, claude("second", &on.folder)).await.unwrap();
    assert_eq!(questions(state).await.len(), 1);
    assert_eq!(refusal(state, GIVE, answer).await, "folder_trust_not_asked");
    assert!(trusted(&on).is_empty());
}

/// Of one answer that arrives twice at once, only the first counts. While the
/// start goes on or ends, none does.
#[tokio::test]
async fn an_answer_counts_once_and_only_while_the_start_rests() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    put_key(state, 1);
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    let answer = trust(state, 1, &question["operationId"], &on.folder, now());

    let agent = AgentIdV1::new(question["agentId"].as_str().unwrap()).unwrap();
    let going_on = state.agent_operations.acquire(&agent).await;
    let busy = refusal(state, GIVE, answer.clone()).await;
    assert_eq!(busy, "folder_trust_not_asked");
    assert!(trusted(&on).is_empty());
    drop(going_on);

    let (first, second) = tokio::join!(
        call(state, GIVE, answer.clone()),
        call(state, GIVE, answer.clone())
    );
    first.unwrap();
    assert_eq!(second.unwrap_err().code, "folder_trust_answer_used");
    assert_eq!(trusted(&on), [on.folder.as_str()]);
}

/// The question stands, and the app hears that it can be asked again.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_that_cannot_be_written_leaves_the_question() {
    let on = server().await;
    let state = &on.state;
    let mut changes = state.folder_questions.changes().feed();
    put_key(state, 1);
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    while changes.queued().is_some() {}
    let record = on._root.path().join(".claude.json");
    let elsewhere = on._root.path().join("elsewhere/claude.json");
    fs::rename(&record, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &record).unwrap();
    let before = fs::read(&elsewhere).unwrap();

    let answer = trust(state, 1, &question["operationId"], &on.folder, now());
    assert_eq!(
        refusal(state, GIVE, answer).await,
        "folder_trust_not_written"
    );
    assert_eq!(fs::read(&elsewhere).unwrap(), before);
    assert!(record.is_symlink());
    assert!(changes.queued().is_some(), "the app reads it again");
    assert_eq!(questions(state).await, [question]);
}

/// A start can wait for hours. Its folder has to be as private at the answer as
/// when the person was asked.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_others_can_write_to_since_the_question_is_asked_about_again() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    put_key(state, 1);
    let folder = Path::new(&on.folder);
    let mode = |mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o755);
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    let owned = fs::metadata(folder).unwrap();
    let shared = Accounts::shared_group(owned.uid(), owned.gid());

    mode(0o775);
    let at = now();
    let operation = &question["operationId"];
    let answer = trust(state, 1, operation, &on.folder, at);
    let record = on._root.path().join(".claude.json");
    let before = fs::read(&record).unwrap();
    let given = give_by(state, &answer, shared.clone()).await;
    assert_eq!(given.unwrap_err().code, "folder_trust_folder_changed");
    assert_eq!(fs::read(&record).unwrap(), before);
    assert!(on.launcher.requests().is_empty());
    // Private again, and the person is asked anew.
    mode(0o755);
    settle(state, &question, "go_on").await.unwrap();
    assert_eq!(questions(state).await[0]["folder"], on.folder.as_str());
    let answer = trust(state, 1, operation, &on.folder, at + 1);
    give_by(state, &answer, shared).await.unwrap();
    assert_eq!(trusted(&on), [on.folder.as_str()]);
}

/// Who may write to a folder can change between the two checks of an answer.
#[cfg(unix)]
struct SharedAfter {
    looks: std::sync::atomic::AtomicUsize,
    private: Accounts,
    shared: Accounts,
}

#[cfg(unix)]
impl SharedAfter {
    fn now(&self) -> &Accounts {
        if self.looks.load(Ordering::SeqCst) > 1 {
            &self.shared
        } else {
            &self.private
        }
    }
}

#[cfg(unix)]
impl AccountDirectory for SharedAfter {
    fn account(&self, uid: u32) -> Option<crate::owner_write_access::Account> {
        self.looks.fetch_add(1, Ordering::SeqCst);
        self.now().account(uid)
    }

    fn group(&self, gid: u32) -> Option<crate::owner_write_access::Group> {
        self.now().group(gid)
    }

    fn primary_group_holders(&self, gid: u32) -> Option<Vec<u32>> {
        self.now().primary_group_holders(gid)
    }
}

/// The last check is the one under the locks of the provider's record.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_others_can_write_to_since_the_first_check_is_not_trusted() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    put_key(state, 1);
    let folder = Path::new(&on.folder);
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    start(state, claude("held", &on.folder)).await.unwrap();
    let question = questions(state).await.remove(0);
    fs::set_permissions(folder, fs::Permissions::from_mode(0o775)).unwrap();
    let owned = fs::metadata(folder).unwrap();
    let accounts = SharedAfter {
        looks: std::sync::atomic::AtomicUsize::new(0),
        private: Accounts::private_group(owned.uid(), owned.gid()),
        shared: Accounts::shared_group(owned.uid(), owned.gid()),
    };
    let answer = trust(state, 1, &question["operationId"], &on.folder, now());
    let given = give_by(state, &answer, accounts).await;
    assert_eq!(given.unwrap_err().code, "folder_trust_folder_changed");
    assert!(trusted(&on).is_empty());
}

/// A worktree start is asked about its repository. That has to be private, and
/// the worktree's repository, at the answer too.
#[cfg(unix)]
#[tokio::test]
async fn a_worktrees_repository_is_trusted_only_while_it_still_is_that() {
    for change in ["none", "shared", "unlinked"] {
        let on = server().await;
        let state = &on.state;
        let _app = state.folder_questions.changes().feed();
        put_key(state, 1);
        let folder = Path::new(&on.folder);
        commit_repository(folder);
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
        let mut request = claude("held", &on.folder);
        request.as_object_mut().unwrap().remove("worktree");
        start(state, request).await.unwrap();
        let question = questions(state).await.remove(0);
        assert_eq!(question["folder"], on.folder.as_str());

        if change == "shared" {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o775)).unwrap();
        }
        if change == "unlinked" {
            let run = recorded(state, "held").await;
            let made = state.store.workspace(&run.plan.workspace_id).await;
            let link = Path::new(&made.unwrap().unwrap().root_path).join(".git");
            fs::write(link, "gitdir: /nowhere\n").unwrap();
        }
        let owned = fs::metadata(folder).unwrap();
        let shared = Accounts::shared_group(owned.uid(), owned.gid());
        let answer = trust(state, 1, &question["operationId"], &on.folder, now());
        let given = give_by(state, &answer, shared).await;
        if change == "none" {
            given.unwrap();
            assert_eq!(trusted(&on), [on.folder.as_str()]);
        } else {
            let refused = given.unwrap_err().code;
            assert_eq!(refused, "folder_trust_folder_changed", "{change}");
            assert!(trusted(&on).is_empty(), "{change}");
        }
    }
}

/// The path names another folder now, through a link or in its place.
#[tokio::test]
async fn a_folder_replaced_since_the_question_is_not_trusted() {
    for link in [
        #[cfg(unix)]
        true,
        false,
    ] {
        let on = server().await;
        let state = &on.state;
        let _app = state.folder_questions.changes().feed();
        put_key(state, 1);
        start(state, claude("held", &on.folder)).await.unwrap();
        let question = questions(state).await.remove(0);
        let folder = Path::new(&on.folder);
        let moved = folder.with_file_name("moved");
        let other = folder.with_file_name("other");
        fs::create_dir(&other).unwrap();
        fs::rename(folder, &moved).unwrap();
        if link {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&other, folder).unwrap();
        } else {
            fs::rename(&other, folder).unwrap();
        }

        let answer = trust(state, 1, &question["operationId"], &on.folder, now());
        let refused = refusal(state, GIVE, answer).await;
        assert_eq!(refused, "folder_trust_folder_changed", "a link: {link}");
        assert!(trusted(&on).is_empty());
        assert!(on.launcher.requests().is_empty());
        assert_eq!(questions(state).await.len(), 1, "it still waits");
    }
}

/// A restart of the backend forgets nothing of the folder. A start that nothing
/// is kept of, as from before Dure kept it, is asked about again first.
#[tokio::test]
async fn a_restarted_backend_still_knows_the_folder() {
    for kept in [true, false] {
        let mut on = server().await;
        let _app = on.state.folder_questions.changes().feed();
        put_key(&on.state, 1);
        start(&on.state, claude("held", &on.folder)).await.unwrap();
        let question = questions(&on.state).await.remove(0);
        on.state.folder_questions = crate::folder_questions::FolderQuestions::default();
        let _app = on.state.folder_questions.changes().feed();
        let state = &on.state;
        let operation = &question["operationId"];
        let at = now();
        if !kept {
            fs::remove_file(state.home.join("folder-questions-asked.json")).unwrap();
            let answer = trust(state, 1, operation, &on.folder, at);
            let refused = refusal(state, GIVE, answer).await;
            assert_eq!(refused, "folder_trust_folder_changed");
            assert!(trusted(&on).is_empty());
            settle(state, &question, "go_on").await.unwrap();
            assert!(on.launcher.requests().is_empty(), "it still waits");
        }
        let answer = trust(state, 1, operation, &on.folder, at + 1);
        call(state, GIVE, answer).await.unwrap();
        assert_eq!(trusted(&on), [on.folder.as_str()]);
    }
}

/// The projects at `folders`, trusted by the app with the key of `seed`.
fn trust_projects(state: &ServiceState, seed: u8, folders: &[&str], at_ms: u64) -> Value {
    let folders: Vec<String> = folders.iter().map(|folder| folder.to_string()).collect();
    let bytes = project_trust_bytes(&state.scope_id, &folders, at_ms);
    json!({
        "schemaVersion": 1,
        "folders": folders,
        "signed": sealed(seed, &bytes, at_ms),
    })
}

/// The projects a provider would still ask about, by the folder each means.
async fn untrusted_folders(state: &ServiceState, folders: &[&str]) -> Value {
    on_record(state, folders).await["projects"].take()
}

/// Those, and the ones every provider trusts already.
async fn on_record(state: &ServiceState, folders: &[&str]) -> Value {
    let body = json!({ "schemaVersion": 1, "folders": folders });
    call(state, UNTRUSTED_PROJECTS, body).await.unwrap()
}

/// The person added the project in their app: no start in it asks, a new
/// worktree's included (#4448).
#[tokio::test]
async fn a_start_in_a_project_the_person_added_asks_nothing() {
    let on = server().await;
    let state = &on.state;
    let _app = state.folder_questions.changes().feed();
    commit_repository(Path::new(&on.folder));
    put_key(state, 1);
    let asked = json!([{ "project": on.folder, "folder": on.folder }]);
    assert_eq!(untrusted_folders(state, &[&on.folder]).await, asked);

    let at = now();
    let given = trust_projects(state, 1, &[&on.folder], at);
    call(state, GIVE_PROJECTS, given.clone()).await.unwrap();
    assert_eq!(trusted(&on), [on.folder.as_str()]);
    let trusts = json!({ "schemaVersion": 1, "projects": [], "trusted": [on.folder] });
    assert_eq!(on_record(state, &[&on.folder]).await, trusts);
    // Without a folder of its own, a start gets a new worktree.
    let mut worktree = claude("worktree", &on.folder);
    worktree.as_object_mut().unwrap().remove("worktree");
    start(state, worktree).await.unwrap();
    assert!(questions(state).await.is_empty());
    let launched = on.launcher.requests();
    assert_eq!(launched.len(), 1);
    assert_ne!(launched[0].working_directory, on.folder);

    // It counts once, and goes as any other answer does.
    let again = refusal(state, GIVE_PROJECTS, given).await;
    assert_eq!(again, "folder_trust_answer_used");
    let back = take_back(state, &on.folder, at, at + 1);
    call(state, TAKE_BACK, back).await.unwrap();
    assert!(trusted(&on).is_empty());
}

#[tokio::test]
async fn projects_are_trusted_only_by_the_apps_signature_over_exactly_them() {
    let on = server().await;
    let state = &on.state;
    let folder = on.folder.as_str();
    let at = now();
    let right = trust_projects(state, 1, &[folder], at);
    let no_key = refusal(state, GIVE_PROJECTS, right.clone()).await;
    assert_eq!(no_key, "folder_trust_no_key");
    put_key(state, 1);
    let mut more = right.clone();
    more["folders"] = json!([folder, "/elsewhere"]);
    let mut a_start = right.clone();
    let bytes = folder_trust_bytes(&state.scope_id, "", &claudes(folder), at);
    a_start["signed"] = sealed(1, &bytes, at);
    let mut elsewhere = right.clone();
    let bytes = project_trust_bytes("another", &[folder.to_string()], at);
    elsewhere["signed"] = sealed(1, &bytes, at);
    let mut none = right.clone();
    none["folders"] = json!([]);
    for (body, code) in [
        (
            trust_projects(state, 2, &[folder], at),
            "folder_trust_other_app",
        ),
        (more, "folder_trust_not_signed"),
        (a_start, "folder_trust_not_signed"),
        (
            trust_projects(state, 1, &[folder], at - 6 * MINUTE),
            "folder_trust_answer_expired",
        ),
        (none, "folder_trust_request_invalid"),
        (elsewhere, "folder_trust_not_signed"),
        (
            trust_projects(state, 1, &[folder], at + 6 * MINUTE),
            "folder_trust_answer_expired",
        ),
    ] {
        assert_eq!(refusal(state, GIVE_PROJECTS, body).await, code);
    }
    assert!(trusted(&on).is_empty());
}

/// The home folder and one others can write to are neither offered nor trusted,
/// and keep no other project from it.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_no_project_may_be_is_left_out() {
    use std::os::unix::fs::PermissionsExt as _;

    let on = server().await;
    let state = &on.state;
    put_key(state, 1);
    let home = dunce::canonicalize(on._root.path()).unwrap();
    let open = home.join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let folders = [home.to_str().unwrap(), open.to_str().unwrap(), &on.folder];
    let asked = json!([{ "project": on.folder, "folder": on.folder }]);
    let offered = json!({ "schemaVersion": 1, "projects": asked, "trusted": [] });
    assert_eq!(on_record(state, &folders).await, offered);
    // The app says why where that is the only reason (#4448).
    let at = now();
    for (only, before, code) in [
        (&folders[..1], 2_000, "folder_trust_home_folder"),
        (&folders[1..2], 1_000, "folder_trust_folder_shared"),
    ] {
        let alone = trust_projects(state, 1, only, at - before);
        let refused = call(state, GIVE_PROJECTS, alone).await.unwrap_err();
        assert_eq!(refused.code, code);
    }
    let given = trust_projects(state, 1, &folders, at);
    let refused = call(state, GIVE_PROJECTS, given).await.unwrap_err();
    assert_eq!(refused.code, "folder_trust_not_written");
    assert_eq!(trusted(&on), [on.folder.as_str()]);
}

/// A worktree the person adds means its repository, and itself for a provider
/// that asks in each.
#[tokio::test]
async fn a_worktree_the_person_added_is_trusted_with_its_repository() {
    let on = server().await;
    let state = &on.state;
    let home = dunce::canonicalize(on._root.path()).unwrap();
    let agy = home.join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    fs::write(&agy, "{}").unwrap();
    commit_repository(Path::new(&on.folder));
    let worktree = home.join("beside");
    let worktree = worktree.to_str().unwrap();
    let added = std::process::Command::new("git")
        .args(["worktree", "add", "--quiet", "--detach", worktree])
        .current_dir(&on.folder)
        .status();
    assert!(added.unwrap().success());
    put_key(state, 1);
    let asked = json!([{ "project": worktree, "folder": on.folder }]);
    assert_eq!(untrusted_folders(state, &[worktree]).await, asked);
    let given = trust_projects(state, 1, &[worktree], now());
    call(state, GIVE_PROJECTS, given).await.unwrap();
    assert_eq!(trusted(&on), [on.folder.as_str()]);
    let agy: Value = serde_json::from_slice(&fs::read(&agy).unwrap()).unwrap();
    assert_eq!(agy["trustedWorkspaces"], json!([on.folder, worktree]));
    assert_eq!(
        on_record(state, &[worktree]).await["trusted"],
        json!([worktree])
    );
}

/// An app that says so is heard on its connection and stays, and one that never
/// did leaves with its first byte, as before (#4448).
#[tokio::test]
async fn a_sign_of_life_keeps_only_the_app_that_said_it_gives_them() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    for says_alive in [true, false] {
        let on = server().await;
        let state = Arc::new(on.state);
        let mut wire = orchestration_backend_request(&state, "questions-feed", "", Value::Null);
        wire.operation = crate::folder_questions::SUBSCRIBE.into();
        wire.expected.required_capabilities = vec![PERSISTENT_CONNECTION_CAPABILITY.into()];
        if says_alive {
            let says = crate::agent_change_feed::SAYS_ALIVE;
            wire.expected.required_capabilities.push(says.into());
        }
        wire.body = json!({ "schemaVersion": 1 });
        wire.connection = Some(BackendConnection {
            mode: PERSISTENT_CONNECTION_MODE.into(),
        });
        let (client, served) = crate::fixture_stream::pair().await;
        let feed = crate::agent_change_feed::handle_subscription(
            Arc::clone(&state),
            BufReader::new(served),
            wire,
            |state| state.folder_questions.changes(),
        );
        let task = tokio::spawn(feed);
        let (read, mut write) = client.into_split();
        let mut lines = BufReader::new(read).lines();
        let opened = lines.next_line().await.unwrap().unwrap();
        let opened: Value = serde_json::from_str(&opened).unwrap();
        assert_eq!(opened["result"]["schemaVersion"], 1, "{opened}");
        // Past the look at what came with the request itself.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        write.write_all(b"\n").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let changes = state.folder_questions.changes();
        assert_eq!(changes.followed(), says_alive);
        changes.announce(&AgentIdV1::new("agent-1").unwrap());
        let event = lines.next_line().await.unwrap();
        assert_eq!(event.is_some(), says_alive);
        drop((lines, write));
        task.await.unwrap().unwrap();
    }
}
