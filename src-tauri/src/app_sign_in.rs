//! The desktop's credential store for connected apps.

use dure_app::app_sign_in::{ConnectionIdV1, SignInStore, StoreError};
use zeroize::Zeroizing;

use crate::keystore::{Class, Item, Keystore, KeystoreError};

pub struct SystemSignIns(Option<Keystore>);

impl SystemSignIns {
    pub fn open() -> Self {
        let store = crate::app_home::app_root_resolution()
            .ok()
            .and_then(|(root, _)| Keystore::for_app_root(&root).ok());
        Self(store)
    }

    pub(crate) fn store(&self) -> Result<&Keystore, StoreError> {
        // Even a disposable QA home must not put a sign-in in a file.
        self.0
            .as_ref()
            .filter(|store| store.class() != Class::File)
            .ok_or(StoreError::Unavailable)
    }
}

impl From<KeystoreError> for StoreError {
    fn from(error: KeystoreError) -> Self {
        match error {
            KeystoreError::Unavailable => Self::Unavailable,
            KeystoreError::Missing => Self::Missing,
            KeystoreError::Exists => Self::Exists,
            KeystoreError::TooLong => Self::TooLong,
        }
    }
}

impl SignInStore for SystemSignIns {
    type Token = Zeroizing<Vec<u8>>;

    fn save(&self, id: &ConnectionIdV1, token: &[u8]) -> Result<(), StoreError> {
        Ok(self.store()?.add(Item::Connection(id), token)?)
    }

    fn load(&self, id: &ConnectionIdV1) -> Result<Self::Token, StoreError> {
        Ok(self.store()?.read(Item::Connection(id))?)
    }

    fn remove(&self, id: &ConnectionIdV1) -> Result<(), StoreError> {
        Ok(self.store()?.remove(Item::Connection(id))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::app_sign_in::{Retention, SignIn};

    #[test]
    fn even_in_a_disposable_home_a_sign_in_never_goes_to_a_file() {
        let (_root, file) = crate::keystore::test_file_store();
        let store = SystemSignIns(Some(file.clone()));
        let id = ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap();
        let token = Zeroizing::new(b"sample".to_vec());
        let sign_in = SignIn::connect(&store, id.clone(), token).unwrap();
        assert_eq!(sign_in.retention(), Retention::UntilQuit);
        assert_eq!(
            file.read(Item::Connection(&id)).err(),
            Some(KeystoreError::Missing)
        );
        assert_eq!(store.load(&id).err(), Some(StoreError::Unavailable));
        assert_eq!(store.remove(&id), Err(StoreError::Unavailable));
        sign_in.disconnect(&store).unwrap();
    }
}
