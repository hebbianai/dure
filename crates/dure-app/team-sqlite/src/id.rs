//! The ids of new records.

use dure_team::host::IdSource;

/// Ids that nobody gave before: 128 bits of the operating system's
/// randomness, never counted and never made from anything. The core writes
/// each kind of id from them.
///
/// A file can be put back as it was some time ago. Members' apps have by
/// then seen ids that this file no longer knows of, and refuse one that
/// comes to mean someone else. Random ids never come again.
pub(crate) struct RandomIds;

impl IdSource for RandomIds {
    fn random(&mut self) -> u128 {
        let mut bytes = [0; 16];
        // Without randomness there is no id to give, and the request that
        // needs one fails.
        getrandom::fill(&mut bytes).expect("the operating system gives randomness");
        u128::from_be_bytes(bytes)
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
                assert_eq!(digits.len(), 32, "{id}");
            })
            .collect();
        assert_eq!(given.len(), 200);
        // Each place takes every digit: none of it is fixed or counted.
        for place in 0..32 {
            let digits: BTreeSet<u8> = given.iter().map(|id| id.as_bytes()[4 + place]).collect();
            assert!(digits.len() > 8, "place {place}: {digits:?}");
        }
    }
}
