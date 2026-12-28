use super::*;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Fixture {
    tokens: RefCell<BTreeMap<ConnectionId, Zeroizing<Vec<u8>>>>,
    slots: [RefCell<Option<Vec<u8>>>; 2],
    unavailable: bool,
    refuse_remove: Cell<bool>,
    refuse_write: Cell<bool>,
}

impl SignInStore for Fixture {
    type Token = Zeroizing<Vec<u8>>;
    fn save(&self, id: &ConnectionId, token: &[u8]) -> std::result::Result<(), StoreError> {
        assert!(!self.unavailable);
        assert!(self
            .tokens
            .borrow_mut()
            .insert(id.clone(), Zeroizing::new(token.to_vec()))
            .is_none());
        Ok(())
    }
    fn load(&self, id: &ConnectionId) -> std::result::Result<Self::Token, StoreError> {
        self.tokens
            .borrow()
            .get(id)
            .cloned()
            .ok_or(StoreError::Missing)
    }
    fn remove(&self, id: &ConnectionId) -> std::result::Result<(), StoreError> {
        if self.refuse_remove.get() {
            return Err(StoreError::Unavailable);
        }
        self.tokens.borrow_mut().remove(id);
        Ok(())
    }
}

impl Vault for Fixture {
    fn index(&self, slot: bool) -> Result<Option<Index>> {
        if self.unavailable {
            return Err("unavailable");
        }
        Ok(self.slots[slot as usize]
            .borrow()
            .as_ref()
            .map(|bytes| serde_json::from_slice(bytes).unwrap()))
    }
    fn add_index(&self, slot: bool, index: &Index) -> Result<()> {
        if self.refuse_write.get() {
            return Err(STORAGE);
        }
        let bytes = serde_json::to_vec(index).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("credential-value"));
        assert!(self.slots[slot as usize].replace(Some(bytes)).is_none());
        Ok(())
    }
    fn clear_index(&self, slot: bool) -> Result<()> {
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

fn granted() -> (Accounts<Fixture>, ConnectionId) {
    let mut book = Accounts::open(Fixture::default()).unwrap();
    book.connect(None, Some("Work".into()), auth("work@example.invalid"))
        .unwrap();
    let id = book.rows()[0].id.clone();
    assert!(!book.find(&id).unwrap().active());
    book.edit(&id, |a| {
        a.project_ids.insert(ProjectIdV1::new("project").unwrap());
    })
    .unwrap();
    (book, id)
}

#[test]
fn a_restart_and_a_renewal_preserve_only_the_selected_mailbox_and_projects() {
    let (book, id) = granted();
    let mut book = Accounts::open(book.store).unwrap();
    assert_eq!(
        book.connect(Some(&id), None, auth("other@example.invalid")),
        Err("wrong_account")
    );
    assert_eq!(
        book.connect(None, None, auth("work@example.invalid")),
        Err("duplicate")
    );
    book.connect(None, None, auth("other@example.invalid"))
        .unwrap();
    assert!(!book.rows()[1].active());
    book.connect(Some(&id), None, auth("work@example.invalid"))
        .unwrap();
    assert_eq!(book.store.tokens.borrow().len(), 2);
    let row = book.find(&id).unwrap();
    assert_eq!(row.label(), "Work <work@example.invalid>");
    assert!(row.active());
    assert_eq!(row.project_ids.len(), 1);
    assert_eq!(&**book.token(&id).unwrap(), b"credential-value");
    book.edit(&id, |a| a.project_ids.clear()).unwrap();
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
    assert!(!book.find(&id).unwrap().active());
    assert!(book
        .finish_removal(&id, |_| Err(oauth::Error::Unavailable))
        .is_err());
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().removing);
    book.store.refuse_remove.set(true);
    assert!(book
        .finish_removal(&id, |value| {
            assert_eq!(value, b"credential-value");
            Ok(())
        })
        .is_err());
    let mut book = Accounts::open(book.store).unwrap();
    assert!(book.find(&id).unwrap().removing);
    assert!(!book.find(&id).unwrap().active());
    book.store.refuse_remove.set(false);
    book.finish_removal(&id, |_| panic!("already revoked"))
        .unwrap();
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
    book.connect(None, None, auth("work@example.invalid"))
        .unwrap();
    let row = &book.rows()[0];
    assert!(row.temporary);
    assert_eq!(&**book.token(&row.id).unwrap(), b"credential-value");
    assert!(book.store.tokens.borrow().is_empty());
    assert!(Accounts::open(book.store).unwrap().rows().is_empty());
}

#[test]
fn a_failed_grant_does_not_publish_the_project_or_replace_the_old_index() {
    let (mut book, id) = granted();
    book.store.refuse_write.set(true);
    assert!(book
        .edit(&id, |a| {
            a.project_ids.insert(ProjectIdV1::new("another").unwrap());
        })
        .is_err());
    assert_eq!(book.find(&id).unwrap().project_ids.len(), 1);
    assert_eq!(
        Accounts::open(book.store)
            .unwrap()
            .find(&id)
            .unwrap()
            .project_ids
            .len(),
        1
    );
}
