use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

#[derive(Default)]
struct Store {
    tokens: RefCell<BTreeMap<ConnectionIdV1, Vec<u8>>>,
    failure: Cell<Option<StoreError>>,
}

impl SignInStore for Store {
    type Token = Vec<u8>;

    fn save(&self, id: &ConnectionIdV1, token: &[u8]) -> Result<(), StoreError> {
        if let Some(error) = self.failure.get() {
            return Err(error);
        }
        let mut tokens = self.tokens.borrow_mut();
        if tokens.contains_key(id) {
            return Err(StoreError::Exists);
        }
        tokens.insert(id.clone(), token.to_vec());
        Ok(())
    }

    fn load(&self, id: &ConnectionIdV1) -> Result<Self::Token, StoreError> {
        if let Some(error) = self.failure.get() {
            return Err(error);
        }
        self.tokens
            .borrow()
            .get(id)
            .cloned()
            .ok_or(StoreError::Missing)
    }

    fn remove(&self, id: &ConnectionIdV1) -> Result<(), StoreError> {
        if let Some(error) = self.failure.get() {
            return Err(error);
        }
        self.tokens.borrow_mut().remove(id);
        Ok(())
    }
}

fn first() -> ConnectionIdV1 {
    ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap()
}

#[test]
fn only_a_connection_id_can_be_restored() {
    let valid = first();
    let encoded = serde_json::to_string(&valid).unwrap();
    assert_eq!(
        serde_json::from_str::<ConnectionIdV1>(&encoded).unwrap(),
        valid
    );
    for invalid in [
        "work",
        &valid.as_str()[1..],
        &valid.as_str().to_uppercase(),
        &format!("{}0", valid.as_str()),
        &format!("/{}", &valid.as_str()[1..]),
    ] {
        assert!(serde_json::from_value::<ConnectionIdV1>(invalid.into()).is_err());
    }
}

#[test]
fn restart_and_disconnect_never_mix_two_sign_ins() {
    let store = Store::default();
    let one = SignIn::connect(&store, first(), b"one".to_vec()).unwrap();
    let other_id = ConnectionIdV1::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let two = SignIn::connect(&store, other_id, b"two".to_vec()).unwrap();
    assert_eq!(one.retention(), Retention::Saved);
    assert_eq!(one.id(), &first());
    drop(one);
    let restored = SignIn::saved(first());
    assert_eq!(
        SignIn::connect(&store, first(), b"two".to_vec()).err(),
        Some(StoreError::Exists)
    );
    restored
        .read(&store, |token| assert_eq!(token, b"one"))
        .unwrap();
    store.failure.set(Some(StoreError::Unavailable));
    assert_eq!(restored.read(&store, |_| ()), Err(StoreError::Unavailable));
    store.failure.set(None);
    restored.disconnect(&store).unwrap();
    assert_eq!(
        SignIn::saved(first()).read(&store, |_| ()),
        Err(StoreError::Missing)
    );
    two.read(&store, |token| assert_eq!(token, b"two")).unwrap();
}

#[test]
fn only_an_unavailable_store_falls_back_to_memory() {
    let store = Store::default();
    assert_eq!(
        SignIn::connect(&store, first(), Vec::new()).err(),
        Some(StoreError::Invalid)
    );
    store.failure.set(Some(StoreError::TooLong));
    assert_eq!(
        SignIn::connect(&store, first(), vec![1]).err(),
        Some(StoreError::TooLong)
    );
    store.failure.set(Some(StoreError::Unavailable));
    let temporary = SignIn::connect(&store, first(), vec![1]).unwrap();
    assert_eq!(temporary.retention(), Retention::UntilQuit);
    store.failure.set(None);
    assert!(store.tokens.borrow().is_empty());
    store.save(&first(), &[2]).unwrap();
    temporary
        .read(&store, |token| assert_eq!(token, &[1]))
        .unwrap();
    temporary.disconnect(&store).unwrap();
    assert_eq!(store.load(&first()).unwrap(), [2]);
}
