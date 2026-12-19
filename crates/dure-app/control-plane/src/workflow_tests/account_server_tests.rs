//! Copying an MCP server between two accounts, as the app asks for it.
use super::*;

const CAPABILITY: &str = "provider_credential_profile.servers.v1";

/// A backend with the accounts Work and Personal of `provider`, and the folder
/// of the provider's home.
async fn accounts_fixture(provider: &str) -> (TempDir, Arc<ServiceState>, PathBuf) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let home = state.descriptor.database_path.parent().unwrap().to_owned();
    let accounts = home.join("accounts");
    fs::create_dir_all(home.join(format!(".{provider}"))).unwrap();
    fs::create_dir_all(&accounts).unwrap();
    fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["work", "personal"] {
        let profile_directory_name = format!("{provider}-{name}");
        let folder = accounts.join(&profile_directory_name);
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let account = provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
            schema_version: 1,
            provider_id: provider.into(),
            reference_id: name.into(),
            profile_directory_name,
        };
        state.credential_profiles.register(account).await.unwrap();
    }
    (root, Arc::new(state), home)
}

async fn ask(state: &Arc<ServiceState>, call: &str, body: Value) -> Value {
    let operation = format!("provider_credential_profile.servers.{call}");
    request_over_test_connection(Arc::clone(state), &operation, CAPABILITY, body).await
}

fn list_body(provider: &str) -> Value {
    json!({
        "schemaVersion": 1, "providerId": provider,
        "fromCredentialId": "work", "toCredentialId": "personal",
    })
}

#[tokio::test]
async fn a_chosen_server_goes_from_one_account_to_another() {
    let (_root, state, home) = accounts_fixture("codex").await;
    let config = |account: &str| home.join(format!("accounts/codex-{account}/config.toml"));
    fs::write(home.join(".codex/config.toml"), "model = \"a\"\n").unwrap();
    let work = "[mcp_servers.linear]\ncommand = \"npx\"\nargs = [\"-y\", \"mcp\"]\n\
        env = { LINEAR_KEY = \"qa-token\" }\n[mcp_servers.docs]\nurl = \"https://a.b/mcp\"\n";
    fs::write(config("work"), work).unwrap();
    let listed = ask(&state, "list", list_body("codex")).await;
    assert!(!listed.to_string().contains("qa-token"), "{listed}");
    let servers = listed["result"]["servers"].clone();
    let expected = json!([
        {
            "name": "docs",
            "runs": { "kind": "address", "text": "a.b" },
            "secretPlaces": [],
            "revision": servers[0]["revision"],
        },
        {
            "name": "linear",
            "runs": { "kind": "command", "text": "npx", "argumentCount": 2 },
            "secretPlaces": [
                { "place": "args", "names": [] },
                { "place": "env", "names": ["LINEAR_KEY"] },
            ],
            "revision": servers[1]["revision"],
        },
    ]);
    assert_eq!(servers, expected);

    let mut copy = list_body("codex");
    copy["servers"] = json!([
        { "name": "linear", "revision": servers[1]["revision"] },
        { "name": "docs", "revision": "another" },
    ]);
    let copied = ask(&state, "copy", copy.clone()).await;
    let expected = json!([
        { "name": "linear", "outcome": "copied" },
        { "name": "docs", "outcome": "changed" },
    ]);
    assert_eq!(copied["result"]["servers"], expected, "{copied}");
    let personal = fs::read_to_string(config("personal")).unwrap();
    assert!(personal.contains("LINEAR_KEY = \"qa-token\""), "{personal}");
    assert_eq!(fs::read_to_string(config("work")).unwrap(), work);
    let again = ask(&state, "copy", copy).await;
    assert_eq!(again["result"]["servers"][0]["outcome"], "already_there");
    let left = ask(&state, "list", list_body("codex")).await;
    assert_eq!(left["result"]["servers"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_copy_dure_cannot_make_is_refused() {
    let (_root, state, home) = accounts_fixture("codex").await;
    let invalid = "provider_credential_profile_request_invalid";
    let server = json!([{ "name": "a", "revision": "b" }]);
    let with = |field: &str, value: Value| {
        let mut body = list_body("codex");
        body["servers"] = server.clone();
        body[field] = value;
        body
    };
    for (call, body, code) in [
        ("copy", list_body("codex"), invalid),
        ("copy", with("servers", json!([])), invalid),
        ("copy", with("toCredentialId", json!("work")), invalid),
        ("copy", with("schemaVersion", json!(2)), invalid),
        ("copy", with("later", json!(1)), invalid),
        ("list", with("later", json!(1)), invalid),
        (
            "copy",
            with("toCredentialId", json!("nobody")),
            "provider_credential_profile_unavailable",
        ),
    ] {
        let refused = ask(&state, call, body).await;
        assert_eq!(refused["error"]["code"], code, "{call} {refused}");
    }
    let broken = "model = [ # qa-token\n";
    fs::write(home.join(".codex/config.toml"), broken).unwrap();
    let refused = ask(&state, "list", list_body("codex")).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reasonCode"], "credential_overlay_source_invalid");
    assert!(!refused.to_string().contains("qa-token"), "{refused}");

    // Claude's accounts have no servers of their own.
    let (_root, state, _) = accounts_fixture("claude").await;
    let listed = ask(&state, "list", list_body("claude")).await;
    assert_eq!(listed["result"]["servers"], json!([]), "{listed}");
    let mut body = list_body("claude");
    body["servers"] = server;
    let refused = ask(&state, "copy", body).await;
    assert_eq!(refused["error"]["code"], invalid);
}
