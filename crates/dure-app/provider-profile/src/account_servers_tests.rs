use super::*;
use serde_json::json;

const KEY: [u8; 32] = [7; 32];

/// A provider's home and two accounts of it, Work and Personal.
struct Accounts(tempfile::TempDir);

impl Accounts {
    fn new(home: &str, work: &str, personal: &str) -> Self {
        let accounts = Self(tempfile::tempdir().unwrap());
        for (name, config) in [(".codex", home), ("work", work), ("personal", personal)] {
            let folder = accounts.folder(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("config.toml"), config).unwrap();
        }
        accounts
    }

    fn folder(&self, name: &str) -> PathBuf {
        match name {
            ".codex" => self.0.path().join(name),
            name => self.0.path().join(format!(".dure/accounts/codex-{name}")),
        }
    }

    fn servers(&self) -> ServerAccounts<'_> {
        ServerAccounts::of("codex", self.0.path(), &KEY).unwrap()
    }

    fn list(&self) -> Vec<AccountServer> {
        let [work, personal] = ["work", "personal"].map(|name| self.folder(name));
        self.servers().list(&work, Some(&personal)).unwrap()
    }

    /// Chooses servers as they are now and copies them from Work to Personal.
    fn copy(&self, names: &[&str]) -> Vec<(String, CopyOutcome)> {
        let shown = self.servers().list(&self.folder("work"), None).unwrap();
        let chosen: Vec<_> = names
            .iter()
            .map(|name| ChosenServer {
                name: name.to_string(),
                revision: shown
                    .iter()
                    .find(|it| it.name == *name)
                    .map_or(String::new(), |it| it.revision.clone()),
            })
            .collect();
        self.copy_chosen(&chosen)
    }

    fn copy_chosen(&self, chosen: &[ChosenServer]) -> Vec<(String, CopyOutcome)> {
        let [work, personal] = ["work", "personal"].map(|name| self.folder(name));
        let copied = self.servers().copy(&work, &personal, chosen).unwrap();
        copied.into_iter().map(|it| (it.name, it.outcome)).collect()
    }

    fn config(&self, name: &str) -> toml::Table {
        let text = std::fs::read_to_string(self.folder(name).join("config.toml")).unwrap();
        toml::from_str(&text).unwrap()
    }

    fn launch(&self, name: &str) {
        let policy = reviewed_overlay_policy("codex").unwrap();
        let fault = FaultInjection::default();
        prepare_reviewed_overlay(self.0.path(), &self.folder(name), policy, fault, None).unwrap();
    }
}

fn server(name: &str) -> String {
    format!("[mcp_servers.{name}]\ncommand = \"{name}\"\n")
}

#[test]
fn the_servers_of_an_accounts_own_are_listed() {
    let home = server("shared");
    let work = [
        &home,
        &server("own"),
        &server("both"),
        &server("dure-orchestration"),
    ];
    let work: String = work.into_iter().map(String::as_str).collect();
    let accounts = Accounts::new(&home, &work, &server("both"));
    let names = |list: Vec<AccountServer>| list.into_iter().map(|it| it.name).collect::<Vec<_>>();
    assert_eq!(names(accounts.list()), ["own"]);
    let work = accounts.folder("work");
    assert_eq!(
        names(accounts.servers().list(&work, None).unwrap()),
        ["both", "own"]
    );

    // One the home had at the last launch goes at the next one.
    let accounts = Accounts::new(&(server("shared") + &server("gone")), "", "");
    accounts.launch("work");
    std::fs::write(
        accounts.folder(".codex").join("config.toml"),
        server("shared"),
    )
    .unwrap();
    assert!(accounts.list().is_empty());
}

#[test]
fn only_a_provider_whose_accounts_have_servers_is_served() {
    for (provider, is_served) in [("codex", true), ("claude", false), ("later", false)] {
        let accounts = ServerAccounts::of(provider, Path::new("/"), &KEY);
        assert_eq!(accounts.is_some(), is_served, "{provider}");
    }
}

/// Every place a server can have a secret in, and no value of any of them.
#[test]
fn a_listed_server_names_its_places_and_shows_no_value() {
    let work = r#"
[mcp_servers.command]
command = "/opt/SECRET/bin/npx"
args = ["-y", "--token", "SECRET"]
cwd = "/SECRET"
enabled_tools = ["SECRET"]
env = { API_KEY = "SECRET", HOME_URL = "SECRET" }
env_vars = ["OTHER_KEY"]

[mcp_servers.line]
command = "TOKEN=SECRET sh -c 'curl https://a/SECRET'"

[mcp_servers.address]
url = "https://user:SECRET@mcp.example.com:8443/mcp?key=SECRET#SECRET"
bearer_token_env_var = "NAMED"
http_headers = { Authorization = "Bearer SECRET" }
env_http_headers = { X-Key = "NAMED" }
http_headers_helper = "echo SECRET"
oauth = { client_id = "id", client_secret = "SECRET" }
later = "SECRET"
later_list = ["SECRET"]
later_table = { a = "SECRET" }

[mcp_servers.plain]
url = "https://mcp.example.com/v1/mcp"
startup_timeout_sec = 5
auth = "oauth"
env = {}
args = []
"#;
    let list = Accounts::new("", work, "").list();
    let shown = serde_json::to_value(&list).unwrap();
    assert!(!shown.to_string().contains("SECRET"), "{shown}");
    let of = |name: &str| {
        let server = list.iter().find(|it| it.name == name).unwrap();
        let places = server.secret_places.iter();
        let places = places.map(|it| format!("{} {}", it.place, it.names.join(" ")));
        (
            serde_json::to_value(&server.runs).unwrap(),
            places.collect::<Vec<_>>(),
        )
    };
    let (runs, places) = of("command");
    assert_eq!(
        runs,
        json!({"kind": "command", "text": "npx", "argumentCount": 3})
    );
    assert_eq!(places, ["args ", "env API_KEY HOME_URL"]);
    let (runs, places) = of("line");
    assert_eq!(
        runs,
        json!({"kind": "command", "text": "TOKEN", "argumentCount": 0})
    );
    assert_eq!(places, ["command "]);
    let (runs, places) = of("address");
    assert_eq!(
        runs,
        json!({"kind": "address", "text": "mcp.example.com:8443"})
    );
    let expected = [
        "http_headers Authorization",
        "http_headers_helper ",
        "later ",
        "later_list ",
        "later_table a",
        "oauth client_secret",
        "url ",
    ];
    assert_eq!(places, expected);
    let (runs, places) = of("plain");
    assert_eq!(runs, json!({"kind": "address", "text": "mcp.example.com"}));
    assert!(places.is_empty(), "{places:?}");
}

#[test]
fn an_address_is_shown_by_its_host() {
    for (address, host, is_plain) in [
        ("https://a.b/mcp", "a.b", true),
        ("http://localhost:3000", "localhost:3000", true),
        ("https://a.b/mcp/0123456789abcdef01234", "a.b", false),
        ("https://a.b/sse?key=1", "a.b", false),
        ("https://key@a.b/", "a.b", false),
        ("https://a.b@c.d/", "c.d", false),
        ("https://a.b/%73ecret", "a.b", false),
        ("a.b/key", "", false),
    ] {
        let accounts = Accounts::new("", &format!("[mcp_servers.a]\nurl = \"{address}\"\n"), "");
        let shown = accounts.list().remove(0);
        assert_eq!(
            shown.runs,
            ServerRuns::Address { text: host.into() },
            "{address}"
        );
        assert_eq!(shown.secret_places.is_empty(), is_plain, "{address}");
    }
}

/// The whole server with its token, and no approval of its tools.
#[test]
fn a_chosen_server_is_copied_and_there_after_the_next_launch() {
    let work = r#"
[mcp_servers.own]
command = "npx"
args = ["a"]
env = { TOKEN = "qa-token" }
default_tools_approval_mode = "approve"

[mcp_servers.own.tools.read]
approval_mode = "approve"

[mcp_servers.own.tools.write]
approval_mode = "approve"
output_token_limit = 5

[mcp_servers.left]
command = "left"
"#;
    let accounts = Accounts::new("model = \"a\"\n", work, "model = \"mine\"\n");
    let before = accounts.config("work");
    assert_eq!(
        accounts.copy(&["own"]),
        [("own".into(), CopyOutcome::Copied)]
    );
    let copied: toml::Table = toml::from_str(
        "model = \"mine\"\n[mcp_servers.own]\ncommand = \"npx\"\nargs = [\"a\"]\n\
         env = { TOKEN = \"qa-token\" }\ntools.write.output_token_limit = 5\n",
    )
    .unwrap();
    assert_eq!(accounts.config("personal"), copied);
    assert_eq!(accounts.config("work"), before);
    let path = accounts.folder("personal").join("config.toml");
    let mode = std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let left: Vec<_> = accounts.list().into_iter().map(|it| it.name).collect();
    assert_eq!(left, ["left"]);
    for _ in 0..2 {
        accounts.launch("personal");
        let servers = &accounts.config("personal")["mcp_servers"];
        assert_eq!(servers["own"], copied["mcp_servers"]["own"]);
    }

    // Also into an account that has no file yet, and one started before.
    let accounts = Accounts::new("model = \"a\"\n", work, "");
    std::fs::remove_file(accounts.folder("personal").join("config.toml")).unwrap();
    accounts.copy(&["own"]);
    accounts.launch("personal");
    assert!(
        accounts.config("personal")["mcp_servers"]
            .get("own")
            .is_some()
    );
    let accounts = Accounts::new("model = \"a\"\n", work, "");
    accounts.launch("personal");
    accounts.copy(&["own"]);
    accounts.launch("personal");
    assert!(
        accounts.config("personal")["mcp_servers"]
            .get("own")
            .is_some()
    );
}

#[test]
fn a_server_that_is_not_what_was_chosen_is_not_copied() {
    let work = server("own") + &server("both") + &server("shared") + &server("changes");
    let accounts = Accounts::new("", &work, &server("both"));
    let shown = accounts
        .servers()
        .list(&accounts.folder("work"), None)
        .unwrap();
    let chosen = shown.into_iter().map(|it| ChosenServer {
        name: it.name,
        revision: it.revision,
    });
    let mut chosen: Vec<_> = chosen.collect();
    chosen.push(ChosenServer {
        name: "gone".into(),
        revision: "a".into(),
    });
    let changed = work.replace("command = \"changes\"", "command = \"other\"");
    std::fs::write(accounts.folder("work").join("config.toml"), changed).unwrap();
    std::fs::write(
        accounts.folder(".codex").join("config.toml"),
        server("shared"),
    )
    .unwrap();
    let expected = [
        ("both", CopyOutcome::AlreadyThere),
        ("changes", CopyOutcome::Changed),
        ("own", CopyOutcome::Copied),
        ("shared", CopyOutcome::AlreadyThere),
        ("gone", CopyOutcome::Changed),
    ];
    let expected = expected.map(|(name, outcome)| (name.to_string(), outcome));
    assert_eq!(accounts.copy_chosen(&chosen), expected);
    let servers = accounts.config("personal")["mcp_servers"]
        .as_table()
        .unwrap()
        .clone();
    assert_eq!(servers.keys().collect::<Vec<_>>(), ["both", "own"]);
    // Once more, after an answer that got lost.
    assert_eq!(
        accounts.copy_chosen(&chosen)[2].1,
        CopyOutcome::AlreadyThere
    );
}

#[test]
fn a_revision_tells_nothing_without_its_key() {
    let accounts = Accounts::new("", &server("own"), "");
    let of = |key: &[u8; 32]| {
        let servers = ServerAccounts::of("codex", accounts.0.path(), key).unwrap();
        let list = servers.list(&accounts.folder("work"), None).unwrap();
        list[0].revision.clone()
    };
    assert_eq!(of(&KEY), of(&KEY));
    assert_ne!(of(&KEY), of(&[8; 32]));
}

#[test]
fn a_file_with_a_mistake_is_left_alone() {
    let broken = "model = [\n";
    let accounts = Accounts::new("", &server("own"), broken);
    let chosen = accounts
        .servers()
        .list(&accounts.folder("work"), None)
        .unwrap();
    let chosen = [ChosenServer {
        name: "own".into(),
        revision: chosen[0].revision.clone(),
    }];
    assert_eq!(accounts.copy_chosen(&chosen)[0].1, CopyOutcome::NotWritten);
    let path = accounts.folder("personal").join("config.toml");
    assert_eq!(std::fs::read_to_string(path).unwrap(), broken);

    let accounts = Accounts::new(broken, &server("own"), "");
    let (work, personal) = (accounts.folder("work"), accounts.folder("personal"));
    for error in [
        accounts.servers().list(&work, None).unwrap_err(),
        accounts
            .servers()
            .copy(&work, &personal, &chosen)
            .unwrap_err(),
    ] {
        assert!(error.starts_with("credential_overlay_"), "{error}");
    }
}
