use super::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub(in crate::mail) struct Fixture {
    tokens: RefCell<BTreeMap<ConnectionIdV1, Zeroizing<Vec<u8>>>>,
    slots: [RefCell<Option<Vec<u8>>>; 2],
    unavailable: bool,
    locked: bool,
    refuse_remove: Cell<bool>,
    refuse_write: Cell<bool>,
    last_write_interactive: Cell<bool>,
    refuse_clear: Cell<bool>,
}

impl SignInStore for Fixture {
    type Token = Zeroizing<Vec<u8>>;
    fn save(&self, id: &ConnectionIdV1, token: &[u8]) -> std::result::Result<(), StoreError> {
        assert!(!self.unavailable);
        assert!(self
            .tokens
            .borrow_mut()
            .insert(id.clone(), Zeroizing::new(token.to_vec()))
            .is_none());
        Ok(())
    }
    fn load(&self, id: &ConnectionIdV1) -> std::result::Result<Self::Token, StoreError> {
        self.tokens
            .borrow()
            .get(id)
            .cloned()
            .ok_or(StoreError::Missing)
    }
    fn remove(&self, id: &ConnectionIdV1) -> std::result::Result<(), StoreError> {
        if self.refuse_remove.get() {
            return Err(StoreError::Unavailable);
        }
        self.tokens.borrow_mut().remove(id);
        Ok(())
    }
}

impl Vault for Fixture {
    fn temporary_only(&self) -> bool {
        self.unavailable
    }

    fn index(&self, slot: bool) -> Result<Option<Index>> {
        if self.locked {
            return Err("unavailable");
        }
        Ok(self.slots[slot as usize]
            .borrow()
            .as_ref()
            .map(|bytes| serde_json::from_slice(bytes).unwrap()))
    }
    fn add_index(&self, slot: bool, index: &Index) -> Result<()> {
        self.last_write_interactive
            .set(crate::keystore::prompts_allowed());
        if self.refuse_write.get() {
            return Err(STORAGE);
        }
        let bytes = serde_json::to_vec(index).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("credential-value"));
        assert!(self.slots[slot as usize].replace(Some(bytes)).is_none());
        Ok(())
    }
    fn clear_index(&self, slot: bool) -> Result<()> {
        if self.refuse_clear.get() {
            return Err(STORAGE);
        }
        self.slots[slot as usize].take();
        Ok(())
    }
}

fn auth(email: &str) -> oauth::Authorized {
    oauth::Authorized {
        email: email.into(),
        token: Zeroizing::new(b"credential-value".to_vec()),
    }
}

fn project(id: &str) -> Project {
    Project {
        id: dure_app::ProjectIdV1::new(id).unwrap(),
        scope_id: "scope".into(),
        root_id: "root".into(),
        repository_id: "repository".into(),
    }
}

fn granted() -> (Accounts<Fixture>, ConnectionIdV1) {
    let mut book = Accounts::open(Fixture::default()).unwrap();
    book.connect(
        Service::Mail,
        None,
        Some("Work".into()),
        auth("work@example.invalid"),
    )
    .unwrap();
    let id = book.rows()[0].id.clone();
    assert!(!book.find(&id).unwrap().active());
    book.edit(&id, |a| {
        a.projects.insert(project("project"));
    })
    .unwrap();
    (book, id)
}

#[test]
fn a_restart_and_a_renewal_preserve_only_the_selected_mailbox_and_projects() {
    let (book, id) = granted();
    let mut book = Accounts::open(book.store).unwrap();
    assert_eq!(
        book.connect(
            Service::Mail,
            Some(&id),
            None,
            auth("other@example.invalid")
        ),
        Err("wrong_account")
    );
    assert_eq!(
        book.connect(Service::Mail, None, None, auth("work@example.invalid")),
        Err("duplicate")
    );
    book.connect(Service::Mail, None, None, auth("other@example.invalid"))
        .unwrap();
    assert!(!book.rows()[1].active());
    book.connect(Service::Mail, Some(&id), None, auth("work@example.invalid"))
        .unwrap();
    assert_eq!(book.store.tokens.borrow().len(), 2);
    let row = book.find(&id).unwrap();
    assert_eq!(row.label(), "Work <work@example.invalid>");
    assert!(row.active());
    assert_eq!(row.projects.len(), 1);
    assert_eq!(&**book.token(&id).unwrap(), b"credential-value");
    book.edit(&id, |a| a.projects.clear()).unwrap();
    assert!(!Accounts::open(book.store)
        .unwrap()
        .find(&id)
        .unwrap()
        .active());
}

#[test]
fn disconnect_ends_access_before_revocation_and_retries_only_unfinished_steps() {
    let (mut book, id) = granted();
    book.begin_removal(&id).unwrap();
    book.save_restrictions().unwrap();
    assert!(!book.find(&id).unwrap().active());
    assert_eq!(
        &**book.revocation(&id).unwrap().unwrap(),
        b"credential-value"
    );
    // Quit before the provider answered.
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().removing);
    assert!(book.revocation(&id).unwrap().is_some());
    book.store.refuse_remove.set(true);
    assert!(book.finish_removal(&id).is_err());
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().removing);
    assert!(!book.find(&id).unwrap().active());
    assert!(book.revocation(&id).unwrap().is_none());
    book.store.refuse_remove.set(false);
    book.finish_removal(&id).unwrap();
    assert!(book.store.tokens.borrow().is_empty());
    assert!(Accounts::open(book.store).unwrap().rows().is_empty());
}

#[test]
fn no_store_means_no_writes_and_no_state_after_quit() {
    let mut book = Accounts::open(Fixture {
        unavailable: true,
        ..Fixture::default()
    })
    .unwrap();
    book.connect(Service::Mail, None, None, auth("work@example.invalid"))
        .unwrap();
    let row = &book.rows()[0];
    assert!(row.temporary);
    let id = row.id.clone();
    assert_eq!(&**book.token(&id).unwrap(), b"credential-value");
    assert!(book.store.tokens.borrow().is_empty());
    assert!(Accounts::open(book.store).unwrap().rows().is_empty());
}

#[test]
fn a_failed_grant_does_not_publish_the_project_or_replace_the_old_index() {
    let (mut book, id) = granted();
    book.store.refuse_write.set(true);
    assert!(book
        .edit(&id, |a| {
            a.projects.insert(project("another"));
        })
        .is_err());
    assert_eq!(book.find(&id).unwrap().projects.len(), 1);
    assert_eq!(
        Accounts::open(book.store)
            .unwrap()
            .find(&id)
            .unwrap()
            .projects
            .len(),
        1
    );
}

#[test]
fn a_foreign_higher_generation_cannot_claim_a_credential_by_its_public_name() {
    let (book, _) = granted();
    let mut index = book.store.index(true).unwrap().unwrap();
    index.generation += 1;
    index.accounts[0].credential.binding = [0; 32];
    index.accounts[0].projects.insert(project("other"));
    book.store.add_index(false, &index).unwrap();
    assert!(Accounts::open(book.store).is_err());
}

#[test]
fn a_missing_item_does_not_block_finishing_the_disconnect() {
    let (book, id) = granted();
    book.store.tokens.borrow_mut().clear();
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().removing);
    assert!(book.revocation(&id).unwrap().is_none());
    book.finish_removal(&id).unwrap();
    assert!(book.rows().is_empty());
}

#[test]
fn a_locked_index_is_not_an_empty_set_of_saved_accounts() {
    let (book, _) = granted();
    let mut store = book.store;
    store.locked = true;
    assert!(Accounts::open(store).is_err());
}

#[test]
fn pending_cleanup_survives_a_stop_after_save_and_failed_rollback() {
    let mut book = Accounts::open(Fixture::default()).unwrap();
    let key = random_id().unwrap();
    let bytes = b"credential-value";
    book.commit(Vec::new(), true, Some(Credential::new(key.clone(), bytes)))
        .unwrap();
    book.store.save(&key, bytes).unwrap();
    book.store.refuse_remove.set(true);
    let book = Accounts::open(book.store).unwrap();
    assert_eq!(book.current.retired.len(), 1);
    book.store.refuse_remove.set(false);
    let book = Accounts::open(book.store).unwrap();
    assert!(book.store.tokens.borrow().is_empty());
    assert!(book.rows().is_empty());
}

#[test]
fn removing_a_project_ends_access_even_when_the_next_slot_is_occupied() {
    let (mut book, id) = granted();
    book.edit(&id, |a| {
        a.projects.insert(project("other"));
    })
    .unwrap();
    let slot = book.current.generation.is_multiple_of(2);
    let unrelated = Index {
        generation: book.current.generation - 1,
        ..Index::default()
    };
    book.store.add_index(slot, &unrelated).unwrap();
    book.restrict(&id, |a| {
        a.projects.remove(&project("project"));
    })
    .unwrap();
    assert!(book.save_restrictions().is_err());
    assert!(book.find(&id).unwrap().unsaved);
    assert!(!book.find(&id).unwrap().active());
    assert!(book.store.index(slot).unwrap().is_some());
    book.store.clear_index(slot).unwrap();
    book.save_restrictions().unwrap();
    let reopened = Accounts::open(book.store).unwrap();
    let remaining = reopened.find(&id).unwrap();
    assert!(remaining.active());
    assert_eq!(remaining.projects, [project("other")].into());
}

#[test]
fn disconnect_ends_access_before_the_store_is_writable_and_before_revocation() {
    let (mut book, id) = granted();
    book.store.refuse_write.set(true);
    book.begin_removal(&id).unwrap();
    assert!(book.save_restrictions().is_err());
    assert!(book.find(&id).unwrap().unsaved);
    assert!(!book.find(&id).unwrap().active());
    assert!(book.revocation(&id).is_err());
    book.store.refuse_write.set(false);
    book.save_restrictions().unwrap();
    assert!(book.revocation(&id).unwrap().is_some());
    // The provider revoked it but the local write failed. On reopen,
    // retry the service call and accept its invalid_token answer.
    book.store.refuse_write.set(true);
    assert!(book.finish_removal(&id).is_err());
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.revocation(&id).unwrap().is_some());
    book.store.refuse_write.set(false);
    book.finish_removal(&id).unwrap();
    assert!(book.rows().is_empty());
}

#[test]
fn a_failed_cleanup_can_be_retried_without_restarting_or_restoring_access() {
    let (mut book, id) = granted();
    book.store.refuse_clear.set(true);
    book.edit(&id, |a| a.name = "Updated".into()).unwrap();
    book.begin_removal(&id).unwrap();
    assert!(book.save_restrictions().is_err());
    assert!(!book.find(&id).unwrap().active());
    book.store.refuse_clear.set(false);
    book.save_restrictions().unwrap();
    let reopened = Accounts::open(book.store).unwrap();
    assert!(reopened.find(&id).unwrap().removing);
    assert!(!reopened.find(&id).unwrap().active());
}

fn tracker() -> (Accounts<Fixture>, ConnectionIdV1) {
    let (mut book, mail) = granted();
    assert!(serde_json::to_value(book.find(&mail).unwrap())
        .unwrap()
        .get("service")
        .is_none());
    book.connect(Service::Issues, None, None, auth("studio"))
        .unwrap();
    let id = book.rows()[1].id.clone();
    assert!(!book.find(&id).unwrap().active());
    book.edit(&id, |a| {
        a.projects.insert(project("project"));
    })
    .unwrap();
    let issue = book.find(&id).unwrap();
    assert!(issue.permits(Service::Issues, &project("project")));
    assert!(!issue.permits(Service::Issues, &project("another")));
    assert!(!issue.permits(Service::Mail, &project("project")));
    assert!(!book
        .find(&mail)
        .unwrap()
        .permits(Service::Issues, &project("project")));
    (book, id)
}

#[test]
fn a_new_tracker_grant_gets_a_fresh_id_and_no_projects_even_for_the_same_workspace() {
    for workspace in ["studio", "garden"] {
        let (mut book, id) = tracker();
        assert_eq!(
            book.connect(Service::Issues, None, None, auth(workspace)),
            Err("duplicate")
        );
        assert!(book
            .connect(Service::Mail, Some(&id), None, auth("studio"))
            .is_err());
        book.edit(&id, |a| a.needs_sign_in = true).unwrap();
        book.connect(Service::Issues, Some(&id), None, auth(workspace))
            .unwrap();
        let book = Accounts::open(book.store).unwrap();
        assert!(book.find(&id).is_err());
        let row = &book.rows()[1];
        assert_eq!(row.service, Service::Issues);
        assert_eq!(row.name, workspace);
        assert!(row.projects.is_empty());
        assert!(book.rows()[0].active());
        assert_eq!(book.store.tokens.borrow().len(), 2);
    }
}

fn rotated() -> oauth::Authorized {
    oauth::Authorized {
        email: "studio".into(),
        token: Zeroizing::new(b"new-credential-value".to_vec()),
    }
}

#[test]
fn failed_renewal_save_uses_the_latest_token_and_retries_without_exchanging_again() {
    let (mut book, id) = tracker();
    book.store.refuse_write.set(true);
    assert!(book.renew(&id, rotated()).is_err());
    assert!(book.find(&id).unwrap().renewal_pending());
    assert_eq!(book.token(&id).unwrap(), rotated().token);
    assert_eq!(book.store.tokens.borrow().len(), 2);
    book.store.refuse_write.set(false);
    let (_, token) = book
        .for_call(&id, Service::Issues, &project("project"), None, None)
        .unwrap();
    assert_eq!(token, rotated().token);
    let mut book = Accounts::open(book.store).unwrap();
    assert!(!book.find(&id).unwrap().renewal_pending());
    assert!(book
        .find(&id)
        .unwrap()
        .permits(Service::Issues, &project("project")));
    assert_eq!(book.token(&id).unwrap(), rotated().token);
    assert_eq!(book.store.tokens.borrow().len(), 2);
}

#[test]
fn disconnect_during_renewal_revokes_the_new_token_without_restoring_access() {
    let (mut book, id) = tracker();
    book.begin_removal(&id).unwrap();
    assert_eq!(book.persist_restriction(&id).unwrap(), Service::Issues);
    // Even if the app quits while waiting for renewal, restart denies access.
    let disabled = book
        .store
        .index(book.current.generation % 2 == 1)
        .unwrap()
        .unwrap();
    let row = disabled.accounts.iter().find(|a| a.id == id).unwrap();
    assert!(row.removing && row.projects.is_empty());
    book.renew(&id, rotated()).unwrap();
    assert!(!book.find(&id).unwrap().active());
    book.save_restrictions().unwrap();
    book.save_renewal(&id).unwrap();
    // An inconclusive revocation followed by a restart still needs the new grant.
    let mut book = Accounts::open(book.store).unwrap();
    assert!(!book.find(&id).unwrap().active());
    assert_eq!(book.revocation(&id).unwrap().unwrap(), rotated().token);
    book.finish_removal(&id).unwrap();
    assert_eq!(book.store.tokens.borrow().len(), 1);
    assert!(Accounts::open(book.store).unwrap().find(&id).is_err());
}

#[test]
fn renewing_credentials_preserves_the_grant_revision() {
    let studio = project("studio");
    let address = "https://notes.example/mcp";
    let (mut book, id) = custom_book(address, studio.clone());
    let revision = |book: &mut Accounts<_>| {
        book.for_call(&id, Service::Custom, &studio, None, None)
            .unwrap()
            .0
    };
    let before = revision(&mut book);
    book.save_rule(&id, rule("studio")).unwrap();
    assert_eq!(revision(&mut book), before);
    renew_other(&mut book);
    assert_eq!(revision(&mut book), before);
    book.renew(&id, auth(address)).unwrap();
    assert_eq!(revision(&mut book), before);
    assert!(serde_json::to_value(book.find(&id).unwrap())
        .unwrap()
        .get("revision")
        .is_none());
    let book = Accounts::open(book.store).unwrap();
    let saved = book.find(&id).unwrap().rule(&studio, "send").unwrap();
    assert_eq!(saved.id, rule("studio").id);
    assert_eq!(saved.digest, rule("studio").digest);
}

#[test]
fn approval_uses_the_renewed_token_or_stops_if_the_exchange_is_refused() {
    use crate::mail::TokenRequest;
    use oauth::Error;
    use std::time::{Duration, Instant};

    let address = "https://notes.example/mcp";
    let studio = project("studio");
    let (mut book, id) = custom_book(address, studio.clone());
    let revision = book.find(&id).unwrap().revision;
    let request = TokenRequest {
        server: None,
        id: &id,
        service: Service::Custom,
        project: &studio,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    for refused in [true, false] {
        let ready = request.prepare(
            &mut Some(revision),
            |expected, fresh| book.for_call(&id, Service::Custom, &studio, expected, fresh),
            |token| {
                assert_eq!(token, b"credential-value");
                if refused {
                    return Err(Error::Reconnect);
                }
                Ok(Some(oauth::Authorized {
                    email: address.into(),
                    ..rotated()
                }))
            },
        );
        if refused {
            assert_eq!(ready, Err(Error::Reconnect));
            assert!(book.find(&id).unwrap().active());
        } else {
            assert_eq!(ready.unwrap(), rotated().token);
        }
        assert_eq!(book.find(&id).unwrap().revision, revision);
    }
    assert_eq!(book.token(&id).unwrap(), rotated().token);
}

#[test]
fn putting_the_project_back_does_not_restore_the_waiting_grant() {
    let studio = project("studio");
    let (mut book, id) = custom_book("https://notes.example/mcp", studio.clone());
    let before = book.find(&id).unwrap().revision;
    book.edit(&id, |row| row.projects.clear()).unwrap();
    book.edit(&id, |row| {
        row.projects.insert(studio.clone());
    })
    .unwrap();
    assert_eq!(
        book.for_call(&id, Service::Custom, &studio, Some(before), None),
        Err("unavailable")
    );
}

#[test]
fn removing_a_project_drops_only_its_rules_and_disconnect_drops_the_rest() {
    let studio = project("studio");
    let (mut book, id) = custom_book("https://notes.example/mcp", studio.clone());
    book.edit(&id, |row| {
        row.projects.insert(project("other"));
    })
    .unwrap();
    book.save_rule(&id, rule("studio")).unwrap();
    book.save_rule(&id, rule("other")).unwrap();
    book.restrict(&id, |row| {
        row.projects.remove(&studio);
    })
    .unwrap();
    book.save_restrictions().unwrap();
    book.edit(&id, |row| {
        row.projects.insert(studio.clone());
    })
    .unwrap();
    let mut book = Accounts::open(book.store).unwrap();
    let row = book.find(&id).unwrap();
    assert!(row.rule(&studio, "send").is_none());
    assert!(row.rule(&project("other"), "send").is_some());
    book.begin_removal(&id).unwrap();
    book.save_restrictions().unwrap();
    let book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().rules.is_empty());
}

#[test]
fn removal_during_exchange_saves_the_new_token_only_for_revocation() {
    let address = "https://notes.example/mcp";
    let studio = project("studio");
    let (mut book, id) = custom_book(address, studio.clone());
    let (before, _) = book
        .for_call(&id, Service::Custom, &studio, None, None)
        .unwrap();
    book.begin_removal(&id).unwrap();
    let fresh = oauth::Authorized {
        email: address.into(),
        ..rotated()
    };
    assert_eq!(
        book.for_call(&id, Service::Custom, &studio, Some(before), Some(fresh)),
        Err("unavailable")
    );
    book.persist_restriction(&id).unwrap();
    assert_eq!(book.revocation(&id).unwrap().unwrap(), rotated().token);
}

#[test]
fn an_expired_sign_in_disables_the_connection_but_missing_permission_does_not() {
    use crate::mail::{finish, Answer};
    use oauth::Error;

    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    let revision = book.find(&id).unwrap().revision;
    assert!(matches!(
        finish(&mut book, &id, revision, true, Err(Error::Forbidden)),
        Ok(Answer::NoAccess)
    ));
    assert!(book.find(&id).unwrap().active());
    assert!(matches!(
        finish(&mut book, &id, revision, true, Err(Error::Reconnect)),
        Ok(Answer::Reconnect)
    ));
    assert!(book.find(&id).unwrap().needs_sign_in);
}

#[test]
fn custom_connections_start_private_and_replace_the_id_on_reconnect() {
    let mut book = Accounts::open(Fixture::default()).unwrap();
    let address = "https://docs.example:8443/mcp?token=secret";
    book.connect(Service::Custom, None, Some("Docs".into()), auth(address))
        .unwrap();
    let id = book.rows()[0].id.clone();
    assert_eq!(book.rows()[0].name, "Docs");
    assert_eq!(book.rows()[0].label(), "docs.example:8443");
    assert!(book.rows()[0].projects.is_empty());
    assert_eq!(
        book.connect(Service::Custom, None, None, auth(address)),
        Err("duplicate")
    );
    book.edit(&id, |a| {
        a.projects.insert(project("studio"));
    })
    .unwrap();
    assert!(book
        .for_call(&id, Service::Issues, &project("studio"), None, None)
        .is_err());
    book.save_rule(&id, rule("studio")).unwrap();
    book.renew(&id, auth(address)).unwrap();
    book.edit(&id, |a| a.needs_sign_in = true).unwrap();
    assert!(book.find(&id).unwrap().rules.is_empty());
    // Reading the previous token for reconnect never marks the row as removing.
    assert!(book.optional_token(&id).unwrap().is_some());
    assert!(!book.find(&id).unwrap().removing);
    book.connect(Service::Custom, Some(&id), None, auth(address))
        .unwrap();
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).is_err());
    assert!(book.rows()[0].projects.is_empty());
    assert!(book.rows()[0].rules.is_empty());
    let id = book.rows()[0].id.clone();
    book.begin_removal(&id).unwrap();
    book.persist_restriction(&id).unwrap();
    book.finish_removal(&id).unwrap();
    assert!(book.store.tokens.borrow().is_empty());
}

#[cfg(unix)]
pub(in crate::mail) fn reopen(book: Accounts<Fixture>) -> Accounts<Fixture> {
    Accounts::open(book.store).unwrap()
}

pub(in crate::mail) fn custom_book(
    address: &str,
    granted: Project,
) -> (Accounts<Fixture>, ConnectionIdV1) {
    let (mut book, _) = tracker();
    book.connect(Service::Custom, None, Some("Notes".into()), auth(address))
        .unwrap();
    let id = book.rows().last().unwrap().id.clone();
    book.edit(&id, |a| {
        a.projects.insert(granted);
    })
    .unwrap();
    (book, id)
}

fn rule(name: &str) -> Rule {
    Rule {
        id: if name == "studio" { "a" } else { "b" }.repeat(32),
        project: project(name),
        tool: "send".into(),
        digest: [42; 32],
    }
}

#[test]
fn rules_require_the_full_custom_grant_and_never_replace_a_different_definition() {
    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    for other in [book.rows()[0].id.clone(), book.rows()[1].id.clone()] {
        assert!(book.save_rule(&other, rule("project")).is_err());
    }
    let mut moved = rule("studio");
    moved.project.root_id = "new-root".into();
    assert!(book.save_rule(&id, moved).is_err());
    book.save_rule(&id, rule("studio")).unwrap();
    let mut second = rule("studio");
    second.id = "later".into();
    book.save_rule(&id, second.clone()).unwrap();
    second.digest[0] += 1;
    assert!(book.save_rule(&id, second).is_err());
    assert!(book.remove_rule(&id, "later").is_err());
    let row = book.find(&id).unwrap();
    assert_eq!(row.rules.len(), 1);
    assert_eq!(row.rules[0].id, rule("studio").id);
    assert!(row.rule(&project("studio"), "delete").is_none());
}

#[test]
fn a_failed_add_grants_nothing_and_a_failed_remove_stops_calls_until_retry() {
    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    book.store.refuse_write.set(true);
    assert_eq!(book.save_rule(&id, rule("studio")), Err(STORAGE));
    assert!(book.find(&id).unwrap().rules.is_empty());
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().rules.is_empty());
    book.store.refuse_write.set(false);
    book.save_rule(&id, rule("studio")).unwrap();
    book.store.refuse_write.set(true);
    book.remove_rule(&id, &rule("studio").id).unwrap();
    let row = book.find(&id).unwrap();
    assert!(row.rules.is_empty() && row.unsaved && !row.active());
    assert!(book.save_rule(&id, rule("studio")).is_err());
    book.store.refuse_write.set(false);
    book.save_restrictions().unwrap();
    let book = Accounts::open(book.store).unwrap();
    let row = book.find(&id).unwrap();
    assert!(row.active() && row.rules.is_empty());
}

#[tokio::test]
async fn a_delayed_retry_saves_the_latest_restrictions_without_replaying_remove() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    book.set_project(&id, project("other"), true).unwrap();
    book.save_rule(&id, rule("studio")).unwrap();
    book.save_rule(&id, rule("other")).unwrap();
    let generation = book.current.generation;
    book.store.refuse_write.set(true);
    let mail = Arc::new(crate::mail::Mail::default());
    mail.track_restrictions(
        &mut book,
        |book| book.remove_rule(&id, &rule("studio").id),
        |book, saved| assert!(!saved && book.pending_restrictions()),
    )
    .unwrap();
    assert!(book.store.last_write_interactive.get());
    let shared = Arc::new(Mutex::new(book));
    let owner = Arc::clone(&shared);
    let start = Instant::now();
    let worker = Arc::clone(&mail);
    let retry = mail.retry_restrictions(move || {
        let book = &mut *owner.lock().unwrap();
        let result = worker.track_restrictions(book, Accounts::save_restrictions, |book, saved| {
            assert!(saved && !book.pending_restrictions());
        });
        // The first automatic attempt also fails. Recover the store
        // without another edit or a press on Retry.
        book.store.refuse_write.set(false);
        result
    });
    let later = async {
        let book = &mut *shared.lock().unwrap();
        book.set_project(&id, project("other"), false).unwrap();
        assert!(book.save_restrictions().is_err());
        assert!(book.set_project(&id, project("other"), true).is_err());
        assert!(!book.find(&id).unwrap().active());
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(retry, later)
    })
    .await
    .unwrap();
    assert!(start.elapsed() >= Duration::from_secs(3));
    let mut book = Arc::into_inner(shared).unwrap().into_inner().unwrap();
    assert!(!book.store.last_write_interactive.get());
    assert!(book.find(&id).unwrap().active());
    book.save_restrictions().unwrap();
    assert_eq!(book.current.generation, generation + 1);
    let reopened = Accounts::open(book.store).unwrap();
    let row = reopened.find(&id).unwrap();
    assert!(row.rules.is_empty());
    assert_eq!(row.projects, [project("studio")].into());
}

#[test]
fn one_save_finishes_all_pending_restrictions_in_the_current_index() {
    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    let mail = book.rows()[0].id.clone();
    book.save_rule(&id, rule("studio")).unwrap();
    book.store.refuse_write.set(true);
    book.remove_rule(&id, &rule("studio").id).unwrap();
    book.restrict(&mail, |row| row.projects.clear()).unwrap();
    assert!(book.save_restrictions().is_err());
    assert!(book.find(&id).unwrap().unsaved && book.find(&mail).unwrap().unsaved);
    let generation = book.current.generation;
    book.store.refuse_write.set(false);
    book.save_restrictions().unwrap();
    assert!(book.find(&id).unwrap().active());
    assert!(!book.find(&mail).unwrap().unsaved);
    assert_eq!(book.current.generation, generation + 1);
    let reopened = Accounts::open(book.store).unwrap();
    assert!(reopened.find(&id).unwrap().rules.is_empty());
    assert!(reopened.find(&mail).unwrap().projects.is_empty());
}

#[test]
fn an_older_desktop_can_read_and_resave_the_index_without_widening_access() {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OldAccount {
        #[serde(default, skip_serializing_if = "Service::is_mail")]
        service: Service,
        id: ConnectionIdV1,
        credential: Credential,
        name: String,
        address: String,
        projects: BTreeSet<Project>,
        needs_sign_in: bool,
        temporary: bool,
        removing: bool,
        revoked: bool,
    }
    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    book.save_rule(&id, rule("studio")).unwrap();
    let slot = book.current.generation % 2 == 1;
    let mut data: serde_json::Value =
        serde_json::from_slice(book.store.slots[slot as usize].borrow().as_ref().unwrap()).unwrap();
    let rows: Vec<OldAccount> = serde_json::from_value(data["accounts"].take()).unwrap();
    data["accounts"] = serde_json::to_value(rows).unwrap();
    data["generation"] = (book.current.generation + 1).into();
    book.store.slots[usize::from(!slot)].replace(Some(serde_json::to_vec(&data).unwrap()));
    let book = Accounts::open(book.store).unwrap();
    let row = book.find(&id).unwrap();
    assert_eq!(row.projects, [project("studio")].into());
    assert!(row.rules.is_empty());
}

pub(in crate::mail) fn renew_other(book: &mut Accounts<impl Vault>) {
    let id = book
        .rows()
        .iter()
        .find(|row| row.service == Service::Issues)
        .unwrap()
        .id
        .clone();
    book.renew(&id, rotated()).unwrap();
}

#[test]
fn an_unknown_condition_or_invalid_id_or_tool_drops_only_that_rule_on_open() {
    let (mut book, id) = custom_book("https://notes.example/mcp", project("studio"));
    book.save_rule(&id, rule("studio")).unwrap();
    let slot = book.current.generation % 2 == 1;
    let mut data = serde_json::to_value(&book.current).unwrap();
    let row = data["accounts"].as_array_mut().unwrap().last_mut().unwrap();
    let mut future = row["rules"][0].clone();
    future["id"] = "c".repeat(32).into();
    future["tool"] = "delete".into();
    let mut bad_id = future.clone();
    bad_id["id"] = "future".into();
    let mut bad_tool = future.clone();
    bad_tool["id"] = "d".repeat(32).into();
    bad_tool["tool"] = "not/a/tool".into();
    future["onlyWhen"] = "new condition".into();
    row["rules"]
        .as_array_mut()
        .unwrap()
        .extend([future, bad_id, bad_tool]);
    book.store.slots[slot as usize].replace(Some(serde_json::to_vec(&data).unwrap()));
    let reopened = Accounts::open(book.store).unwrap();
    assert_eq!(reopened.rows().len(), 3);
    let account = reopened.find(&id).unwrap();
    assert!(account.active());
    assert_eq!(account.rules.len(), 1);
    assert_eq!(account.rules[0].tool, "send");
}
