//! The ids of new records.

use std::fmt::Write as _;

use dure_team::host::IdSource;
use dure_team::id::{AttachmentId, DeliveryId, InvalidToken, PrincipalId, RelationId, ResourceId};

/// Ids that nobody gave before: 128 bits of the operating system's
/// randomness, never counted and never made from anything.
///
/// A file can be put back as it was some time ago. Members' apps have by
/// then seen ids that this file no longer knows of, and refuse one that
/// comes to mean someone else. Random ids never come again.
///
/// One host is excepted: `dure_team::memory`, which counts, so that a test
/// does the same each time. It keeps nothing, its copies share one count,
/// and only tests can build it: it is behind a feature that no production
/// build turns on.
pub(crate) struct RandomIds;

const BYTES: usize = 16;

fn random<T>(prefix: &str) -> T
where
    T: TryFrom<String, Error = InvalidToken>,
{
    let mut bytes = [0; BYTES];
    // Without randomness there is no id to give, and the request that needs
    // one fails.
    getrandom::fill(&mut bytes).expect("the operating system gives randomness");
    let mut id = format!("{prefix}-");
    for byte in bytes {
        let _ = write!(id, "{byte:02x}");
    }
    T::try_from(id).expect("letters, digits and a hyphen are an id")
}

impl IdSource for RandomIds {
    fn relation(&mut self) -> RelationId {
        random("rel")
    }

    fn conversation(&mut self) -> ResourceId {
        random("cnv")
    }

    fn principal(&mut self) -> PrincipalId {
        random("prn")
    }

    fn message(&mut self) -> ResourceId {
        random("msg")
    }

    fn delivery(&mut self) -> DeliveryId {
        random("dlv")
    }

    fn attachment(&mut self) -> AttachmentId {
        random("att")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn no_id_is_like_another() {
        let mut ids = RandomIds;
        let given: BTreeSet<String> = (0..200)
            .map(|_| ids.principal().into())
            .inspect(|id: &String| {
                let digits = id.strip_prefix("prn-").expect("says what it is of");
                assert_eq!(digits.len(), 2 * BYTES, "{id}");
            })
            .collect();
        assert_eq!(given.len(), 200);
        // Each place takes every digit: none of it is fixed or counted.
        for place in 0..2 * BYTES {
            let digits: BTreeSet<u8> = given.iter().map(|id| id.as_bytes()[4 + place]).collect();
            assert!(digits.len() > 8, "place {place}: {digits:?}");
        }
    }
}
