//! The sign-in for one connected app. Only its ID may enter a saved record.

pub mod relay;
pub mod server;

use serde::{Deserialize, Deserializer, Serialize};

/// The desktop generates 16 fresh random bytes per connection. Account labels
/// and project names never select a credential.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ConnectionIdV1(String);

impl ConnectionIdV1 {
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ConnectionIdV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?)
            .ok_or_else(|| serde::de::Error::custom("invalid app connection ID"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoreError {
    Unavailable,
    Missing,
    Exists,
    TooLong,
    Invalid,
}

/// Operations on the local system store. Tokens must wipe their bytes on drop.
pub trait SignInStore {
    type Token: AsRef<[u8]>;

    /// Add only. A new sign-in must never overwrite an existing one.
    fn save(&self, id: &ConnectionIdV1, token: &[u8]) -> Result<(), StoreError>;
    fn load(&self, id: &ConnectionIdV1) -> Result<Self::Token, StoreError>;
    /// Removing an absent item succeeds.
    fn remove(&self, id: &ConnectionIdV1) -> Result<(), StoreError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retention {
    Saved,
    UntilQuit,
}

/// Owned by the desktop. A temporary connection never looks up a saved
/// credential, even if the system store becomes available in the meantime.
pub struct SignIn<S: SignInStore> {
    id: ConnectionIdV1,
    temporary: Option<S::Token>,
}

impl<S: SignInStore> SignIn<S> {
    pub fn connect(store: &S, id: ConnectionIdV1, token: S::Token) -> Result<Self, StoreError> {
        if token.as_ref().is_empty() {
            return Err(StoreError::Invalid);
        }
        match store.save(&id, token.as_ref()) {
            Ok(()) => Ok(Self::saved(id)),
            Err(StoreError::Unavailable) => Self::until_quit(id, token),
            Err(error) => Err(error),
        }
    }

    /// When even the account index is unavailable, keep the new connection
    /// entirely in this process.
    pub fn until_quit(id: ConnectionIdV1, token: S::Token) -> Result<Self, StoreError> {
        if token.as_ref().is_empty() {
            return Err(StoreError::Invalid);
        }
        Ok(Self {
            id,
            temporary: Some(token),
        })
    }

    /// Restore only an ID the desktop recorded as saved.
    pub fn saved(id: ConnectionIdV1) -> Self {
        Self {
            id,
            temporary: None,
        }
    }

    pub fn id(&self) -> &ConnectionIdV1 {
        &self.id
    }

    pub fn retention(&self) -> Retention {
        if self.temporary.is_some() {
            Retention::UntilQuit
        } else {
            Retention::Saved
        }
    }

    pub fn read<T>(&self, store: &S, use_token: impl FnOnce(&[u8]) -> T) -> Result<T, StoreError> {
        let loaded;
        let token = match &self.temporary {
            Some(token) => token,
            None => {
                loaded = store.load(&self.id)?;
                &loaded
            }
        };
        if token.as_ref().is_empty() {
            return Err(StoreError::Invalid);
        }
        Ok(use_token(token.as_ref()))
    }

    pub fn disconnect(self, store: &S) -> Result<(), StoreError> {
        if self.temporary.is_none() {
            store.remove(&self.id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
