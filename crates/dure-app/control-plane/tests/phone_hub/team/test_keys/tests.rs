use super::*;

/// The flag as the QA runner sets it.
fn on() -> Option<&'static OsStr> {
    Some(OsStr::new("1"))
}

/// An account home and a disposable root beside it, as a QA runner
/// makes them.
fn roots() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let temporary = tempfile::tempdir().expect("a directory");
    let account = temporary.path().join("account");
    let qa = temporary.path().join("qa/.dure");
    std::fs::create_dir_all(&account).expect("the account home");
    std::fs::create_dir_all(&qa).expect("the test root");
    (temporary, account, qa)
}

#[test]
fn a_development_host_started_for_a_test_outside_the_account_home_takes_them() {
    let (_temporary, account, qa) = roots();
    assert!(takes(true, on(), &qa, || Some(account.clone())));
}

#[test]
fn a_release_host_never_takes_them_even_when_started_for_a_test() {
    let (_temporary, account, qa) = roots();
    assert!(!takes(false, on(), &qa, || Some(account.clone())));
}

#[test]
fn only_the_flag_set_to_1_turns_them_on() {
    let (_temporary, account, qa) = roots();
    for flag in [
        None,
        Some(OsStr::new("")),
        Some(OsStr::new("0")),
        Some(OsStr::new("true")),
    ] {
        assert!(
            !takes(true, flag, &qa, || Some(account.clone())),
            "{flag:?}"
        );
    }
}

#[test]
fn a_home_in_or_under_the_account_home_never_takes_them() {
    let (_temporary, account, _qa) = roots();
    let default = account.join(".dure");
    let deeper = account.join("work/qa/.dure");
    std::fs::create_dir_all(&default).expect("the default home");
    std::fs::create_dir_all(&deeper).expect("a home deeper in");
    for home in [&account, &default, &deeper] {
        assert!(
            !takes(true, on(), home, || Some(account.clone())),
            "{}",
            home.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_account_home_does_not_hide_where_it_leads() {
    let (temporary, account, _qa) = roots();
    let inside = account.join(".dure");
    std::fs::create_dir_all(&inside).expect("the default home");
    let link = temporary.path().join("looks-elsewhere");
    std::os::unix::fs::symlink(&inside, &link).expect("a link");
    assert!(!takes(true, on(), &link, || Some(account.clone())));
}

#[test]
fn without_an_account_record_or_a_home_that_exists_nothing_is_taken() {
    let (temporary, account, qa) = roots();
    assert!(!takes(true, on(), &qa, || None));
    let missing = temporary.path().join("not-made");
    assert!(!takes(true, on(), &missing, || Some(account.clone())));
}

#[test]
fn the_account_database_is_asked_only_once_the_build_and_the_flag_allow_it() {
    let (_temporary, _account, qa) = roots();
    let asked = || -> Option<std::path::PathBuf> { panic!("the account database was asked") };
    assert!(!takes(false, on(), &qa, asked));
    assert!(!takes(true, None, &qa, asked));
}

#[test]
fn letters_in_another_case_reach_the_same_home() {
    let (temporary, account, _qa) = roots();
    std::fs::create_dir_all(account.join(".dure")).expect("the default home");
    // Where names ignore case this is the account's default root; where
    // they don't, it is no directory at all. Neither takes test keys.
    let shouted = temporary.path().join("ACCOUNT").join(".dure");
    assert!(!takes(true, on(), &shouted, || Some(account.clone())));
}

#[cfg(unix)]
#[test]
fn a_link_on_the_way_to_a_missing_account_home_is_doubt() {
    let (temporary, _account, qa) = roots();
    let link = temporary.path().join("home-link");
    std::os::unix::fs::symlink(temporary.path().join("nowhere"), &link).expect("a link");
    assert!(!takes(true, on(), &qa, || Some(link.join("me"))));
    assert!(!takes(true, on(), &qa, || Some(link.clone())));
}

#[test]
fn an_account_home_that_does_not_exist_holds_no_root() {
    let (temporary, _account, qa) = roots();
    let gone = temporary.path().join("gone");
    assert!(takes(true, on(), &qa, || Some(gone.clone())));
}
