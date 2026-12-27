use super::*;

fn write_override(folder: &Path, endpoint: &str) {
    let body = serde_json::json!({ "hub_push_service_version": 1, "endpoint": endpoint });
    write_file(&folder.join(OVERRIDE_FILE), &body.to_string());
}

/// Written as a person would, whatever the test runner's umask: only this
/// account may change it.
fn write_file(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}

fn send_url(folder: &Path) -> Result<String, &'static str> {
    let address = Address::Home(folder.to_path_buf());
    address
        .resolve()
        .map(|service| service.url(Api::V1, Route::Send).to_string())
}

#[test]
fn without_an_override_both_routes_go_to_the_official_service() {
    let folder = tempfile::tempdir().unwrap();
    let service = Address::Home(folder.path().to_path_buf())
        .resolve()
        .unwrap();
    assert_eq!(
        service.url(Api::V1, Route::Register).as_str(),
        "https://push.dureai.dev/v1/register"
    );
    assert_eq!(
        service.url(Api::V1, Route::Send).as_str(),
        "https://push.dureai.dev/v1/send"
    );
    assert_eq!(
        Address::Home(folder.path().to_path_buf()).in_use(),
        Some(ServiceInUse::Official)
    );
}

#[test]
fn a_custom_base_keeps_its_path_and_is_named_by_its_origin() {
    let folder = tempfile::tempdir().unwrap();
    for (endpoint, expected) in [
        ("https://host.example", "https://host.example/v1/send"),
        (
            "https://host.example/push",
            "https://host.example/push/v1/send",
        ),
        (
            "https://host.example/push/",
            "https://host.example/push/v1/send",
        ),
        (
            "https://host.example:8443/a/b",
            "https://host.example:8443/a/b/v1/send",
        ),
        // In effect, even the official address is a custom service.
        (OFFICIAL, "https://push.dureai.dev/v1/send"),
    ] {
        write_override(folder.path(), endpoint);
        assert_eq!(send_url(folder.path()).unwrap(), expected, "{endpoint}");
        assert!(
            matches!(
                Address::Home(folder.path().to_path_buf()).in_use(),
                Some(ServiceInUse::Custom { .. })
            ),
            "{endpoint}"
        );
    }
    write_override(folder.path(), "https://host.example:8443/a/b");
    assert_eq!(
        Address::Home(folder.path().to_path_buf()).in_use(),
        Some(ServiceInUse::Custom {
            origin: "https://host.example:8443".into()
        })
    );
}

#[test]
fn an_override_that_cannot_be_used_turns_alerts_off_instead_of_falling_back() {
    let folder = tempfile::tempdir().unwrap();
    for endpoint in [
        "http://host.example/",
        "https://user@host.example/",
        "https://user:secret@host.example/",
        "https://host.example/?topic=x",
        "https://host.example/?",
        "https://host.example/#x",
        "https://host.example/#",
        "file:///etc/hosts",
        "not a url",
        "",
    ] {
        write_override(folder.path(), endpoint);
        assert_eq!(send_url(folder.path()), Err(UNUSABLE), "{endpoint}");
    }
    let path = folder.path().join(OVERRIDE_FILE);
    for body in [
        r#"{"hub_push_service_version": 2, "endpoint": "https://host.example/"}"#,
        r#"{"hub_push_service_version": 0, "endpoint": "https://host.example/"}"#,
        r#"{"endpoint": "https://host.example/"}"#,
        r#"{"hub_push_service_version": 1}"#,
        r#"{"hub_push_service_version": 1, "endpoint": "https://host.example/", "extra": 1}"#,
        r#"{"hub_push_service_version": "1", "endpoint": "https://host.example/"}"#,
        "{ not json",
        "",
    ] {
        write_file(&path, body);
        assert_eq!(send_url(folder.path()), Err(UNUSABLE), "{body}");
    }
    // Settings names the file, so the person knows what to fix or remove.
    assert_eq!(
        Address::Home(folder.path().to_path_buf()).in_use(),
        Some(ServiceInUse::Unusable { file: path.clone() })
    );
    // There, but not a file that can be read.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(send_url(folder.path()), Err(UNUSABLE));
}

/// It decides where phone tokens go, so only a file this account wrote and
/// no other may change is taken: anything else turns alerts off, and is
/// never read as a missing file.
#[cfg(unix)]
#[test]
fn an_override_this_account_alone_does_not_control_turns_alerts_off() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(OVERRIDE_FILE);
    let elsewhere = folder.path().join("elsewhere.json");
    let valid = r#"{"hub_push_service_version": 1, "endpoint": "https://host.example/"}"#;
    write_file(&elsewhere, valid);
    symlink(&elsewhere, &path).unwrap();
    assert_eq!(send_url(folder.path()), Err(UNUSABLE), "a link");
    std::fs::remove_file(&path).unwrap();
    symlink(folder.path().join("nowhere.json"), &path).unwrap();
    assert_eq!(send_url(folder.path()), Err(UNUSABLE), "a link to nothing");
    std::fs::remove_file(&path).unwrap();

    write_override(folder.path(), "https://host.example/");
    for mode in [0o620, 0o602, 0o666] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(send_url(folder.path()), Err(UNUSABLE), "{mode:o}");
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        send_url(folder.path()).unwrap(),
        "https://host.example/v1/send"
    );
    let long = format!("https://host.example/{}", "a".repeat(5000));
    write_override(folder.path(), &long);
    assert_eq!(send_url(folder.path()), Err(UNUSABLE), "too large");
}

#[test]
fn a_changed_override_is_read_at_the_next_use() {
    let folder = tempfile::tempdir().unwrap();
    write_override(folder.path(), "https://one.example/");
    assert_eq!(
        send_url(folder.path()).unwrap(),
        "https://one.example/v1/send"
    );
    write_override(folder.path(), "https://two.example/");
    assert_eq!(
        send_url(folder.path()).unwrap(),
        "https://two.example/v1/send"
    );
    write_file(&folder.path().join(OVERRIDE_FILE), "{");
    assert_eq!(send_url(folder.path()), Err(UNUSABLE));
    std::fs::remove_file(folder.path().join(OVERRIDE_FILE)).unwrap();
    assert_eq!(
        send_url(folder.path()).unwrap(),
        "https://push.dureai.dev/v1/send"
    );
}

#[test]
fn a_given_base_is_used_as_is_and_none_is_no_service() {
    let given = Address::Given(Some("https://push.invalid".into()));
    assert_eq!(
        given
            .resolve()
            .unwrap()
            .url(Api::V1, Route::Register)
            .as_str(),
        "https://push.invalid/v1/register"
    );
    assert_eq!(Address::Given(None).resolve(), Err(NO_SERVICE));
    // No hub folder speaks for a given service: Settings names nothing.
    assert_eq!(Address::Given(None).in_use(), None);
    assert!(matches!(given.in_use(), Some(ServiceInUse::Custom { .. })));
}

#[test]
fn the_service_in_use_names_its_kind_for_settings() {
    for (in_use, wire) in [
        (
            ServiceInUse::Official,
            serde_json::json!({ "kind": "official" }),
        ),
        (
            ServiceInUse::Custom {
                origin: "https://host.example".into(),
            },
            serde_json::json!({ "kind": "custom", "origin": "https://host.example" }),
        ),
        (
            ServiceInUse::Unusable {
                file: "/home/me/.dure/phone-hub/hub-push-service.json".into(),
            },
            serde_json::json!({
                "kind": "unusable",
                "file": "/home/me/.dure/phone-hub/hub-push-service.json",
            }),
        ),
    ] {
        assert_eq!(serde_json::to_value(&in_use).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<ServiceInUse>(wire).unwrap(),
            in_use
        );
    }
}

#[test]
fn a_status_field_from_another_build_reads_as_unknown() {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default, deserialize_with = "ServiceInUse::read_known")]
        service: Option<ServiceInUse>,
    }
    let read =
        |status: serde_json::Value| serde_json::from_value::<Status>(status).unwrap().service;
    assert_eq!(
        read(serde_json::json!({ "service": { "kind": "official" } })),
        Some(ServiceInUse::Official)
    );
    for older in [
        serde_json::json!({ "service": "configured" }),
        serde_json::json!({ "service": "none" }),
        serde_json::json!({ "service": { "kind": "later" } }),
        serde_json::json!({ "service": null }),
        serde_json::json!({}),
    ] {
        assert_eq!(read(older.clone()), None, "{older}");
    }
}

/// The service a v2 request names is the one the push service lists: both
/// normalize an endpoint as these shared vectors say (`readAudience`).
#[test]
fn the_audience_is_the_one_the_push_service_lists() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../dure-hub-protocol/testdata/push-audience-v1.json"
    ))
    .unwrap();
    for vector in vectors["vectors"].as_array().unwrap() {
        let endpoint = vector["endpoint"].as_str().unwrap();
        let given = Address::Given(Some(endpoint.to_owned())).resolve().unwrap();
        assert_eq!(
            given.audience(),
            vector["audience"].as_str().unwrap(),
            "{endpoint}"
        );
    }
    let official = Address::Home(tempfile::tempdir().unwrap().path().to_path_buf());
    let official = official.resolve().unwrap();
    assert!(official.official());
    assert_eq!(official.audience(), "https://push.dureai.dev/");
}
