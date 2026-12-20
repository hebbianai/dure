//! Project records of accounts that share their conversations (#2046), as agy
//! 1.6.1 writes them. Made-up projects in temporary homes only.

use super::*;

const PROJECTS: &str = ".gemini/config/projects";
const GARDEN: &str = "99999999-aaaa-4bbb-8ccc-dddddddddddd";

/// All that a record made by Dure may say.
fn small(id: &str, name: &str) -> serde_json::Value {
    serde_json::json!({ "id": id, "name": name, "projectResources": {} })
}

/// A record with what a person allowed in the project.
fn permissive(id: &str, name: &str) -> String {
    serde_json::json!({
        "id": id,
        "name": name,
        "projectResources": { "resources": [
            { "gitFolder": { "folderUri": "file:///work/garden", "allowWrite": true } }
        ] },
        "permissionGrants": { "permissionGrants": { "allow": ["command(*)"] } },
        "settings": { "sandboxMode": false, "shellSetupScript": "echo hello" },
    })
    .to_string()
}

impl Fixture {
    fn record(&self, root: &Path, id: &str) -> PathBuf {
        root.join(PROJECTS).join(format!("{id}.json"))
    }

    /// The account's record of `id`.
    fn own(&self, id: &str) -> PathBuf {
        self.record(&self.account(), id)
    }

    /// The person's record of `id`.
    fn persons(&self, id: &str) -> PathBuf {
        self.record(&self.home(), id)
    }

    fn launch(&self) {
        prepare_launch(AGY, &self.home(), &self.account());
    }
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&read(path.to_path_buf())).unwrap()
}

#[test]
fn a_project_is_introduced_without_what_is_allowed_in_it() {
    let fixture = Fixture::new();
    let (theirs, own) = (permissive(GARDEN, "Garden"), permissive("shed", "Shed"));
    write(&fixture.persons(GARDEN), &theirs);
    write(&fixture.own("shed"), &own);
    fixture.share().unwrap();

    fixture.launch();

    assert_eq!(json(&fixture.own(GARDEN)), small(GARDEN, "Garden"));
    assert_eq!(json(&fixture.persons("shed")), small("shed", "Shed"));
    // Where somebody allowed something, the record is as it was.
    assert_eq!(read(fixture.persons(GARDEN)), theirs);
    assert_eq!(read(fixture.own("shed")), own);
    for root in [fixture.account(), fixture.home()] {
        let names: Vec<_> = contents(&root.join(PROJECTS)).into_keys().collect();
        assert_eq!(
            names,
            [format!("{GARDEN}.json"), "shed.json".into()].map(PathBuf::from),
            "nothing else is left there"
        );
    }
}

#[test]
fn a_record_that_exists_is_never_changed() {
    let fixture = Fixture::new();
    let allowed = permissive("default-cli-project", "CLI Project");
    let own = small("default-cli-project", "CLI Project").to_string();
    write(&fixture.persons("default-cli-project"), &allowed);
    write(&fixture.own("default-cli-project"), &own);
    fixture.share().unwrap();

    fixture.launch();

    assert_eq!(read(fixture.persons("default-cli-project")), allowed);
    assert_eq!(read(fixture.own("default-cli-project")), own);
}

#[test]
fn a_switch_introduces_what_the_source_made_since_its_launch() {
    let fixture = Fixture::new();
    fixture.share().unwrap();
    fixture.launch();
    write(&fixture.own(GARDEN), &permissive(GARDEN, "Garden"));

    introduce_projects(AGY, &fixture.home(), &fixture.account());

    assert_eq!(json(&fixture.persons(GARDEN)), small(GARDEN, "Garden"));
}

#[test]
fn an_account_with_conversations_of_its_own_tells_and_learns_no_project() {
    let fixture = Fixture::new();
    write(&fixture.persons(GARDEN), &permissive(GARDEN, "Garden"));
    write(&fixture.own("shed"), &permissive("shed", "Shed"));

    fixture.launch();
    introduce_projects(AGY, &fixture.home(), &fixture.account());

    assert!(!fixture.own(GARDEN).exists());
    assert!(!fixture.persons("shed").exists());

    // The same after somebody undid the sharing by hand.
    fixture.share().unwrap();
    for name in ["conversations", "brain", "annotations", "presence"] {
        let place = fixture.state().join(name);
        std::fs::remove_file(&place).unwrap();
        std::fs::rename(fixture.state().join("before-sharing").join(name), &place).unwrap();
    }
    let before = contents(&fixture.account().join(PROJECTS));
    fixture.launch();
    assert_eq!(contents(&fixture.account().join(PROJECTS)), before);
    assert!(!fixture.persons("shed").exists());
}

#[test]
fn a_file_that_is_no_record_introduces_nothing() {
    let fixture = Fixture::new();
    write(&fixture.persons("broken"), "not json");
    write(
        &fixture.persons("other-name"),
        &permissive(GARDEN, "Garden"),
    );
    write(&fixture.persons("no-id"), r#"{"name":"Garden"}"#);
    write(
        &fixture.persons("huge"),
        &permissive("huge", &"x".repeat(2_000_000)),
    );
    std::fs::create_dir_all(fixture.persons("folder")).unwrap();
    write(
        &fixture.home().join("elsewhere"),
        &permissive("link", "Link"),
    );
    std::os::unix::fs::symlink(fixture.home().join("elsewhere"), fixture.persons("link")).unwrap();
    write(
        &fixture.home().join(PROJECTS).join("notes.txt"),
        &permissive("notes", "Notes"),
    );
    write(&fixture.persons("nameless"), r#"{"id":"nameless"}"#);
    fixture.share().unwrap();

    fixture.launch();

    let learned: Vec<_> = contents(&fixture.account().join(PROJECTS))
        .into_keys()
        .collect();
    assert_eq!(learned, [PathBuf::from("nameless.json")]);
    assert_eq!(json(&fixture.own("nameless")), small("nameless", ""));
}

#[test]
fn a_refused_change_introduces_nothing() {
    let fixture = Fixture::new();
    write(&fixture.own("shed"), &permissive("shed", "Shed"));
    let _open = Holder::of(&fixture.state().join(format!("presence/{FIRST}.lock")));

    fixture.share().unwrap_err();
    introduce_projects(AGY, &fixture.home(), &fixture.account());

    assert!(!fixture.persons("shed").exists());
}
