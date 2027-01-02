//! The ids a host gives. It gives every one itself, and nobody chooses one.

use crate::id::{
    AttachmentId, DeliveryId, DeviceId, InviteId, PrincipalId, QuoteId, RelationId, ResourceId,
};
use crate::identity::MEMBER_DEVICE;

/// Where new ids come from. A transition never invents one, so the same
/// inputs always give the same outcome: whoever runs a host hands it the
/// randomness, and how an id is written is the same for all of them.
pub trait IdSource {
    /// 128 bits from the system's source of randomness, others each time.
    ///
    /// They are not counted up, not derived from anything and not kept in the
    /// store: a host that was restored from an older copy must not give an id
    /// a second time. The membership log it gets back has that id for someone
    /// else, and an owner's app lets nobody in under an id it has read before.
    fn random(&mut self) -> u128;

    fn relation(&mut self) -> RelationId {
        RelationId::new(written("rel-", self.random())).expect(VALID)
    }

    fn conversation(&mut self) -> ResourceId {
        ResourceId::new(written("cnv-", self.random())).expect(VALID)
    }

    fn principal(&mut self) -> PrincipalId {
        PrincipalId::new(written("prn-", self.random())).expect(VALID)
    }

    /// It begins as no paired phone's does, so neither is taken for the other.
    fn device(&mut self) -> DeviceId {
        DeviceId::new(written(MEMBER_DEVICE, self.random())).expect(VALID)
    }

    fn invite(&mut self) -> InviteId {
        InviteId::new(written("inv-", self.random())).expect(VALID)
    }

    fn message(&mut self) -> ResourceId {
        ResourceId::new(written("msg-", self.random())).expect(VALID)
    }

    fn delivery(&mut self) -> DeliveryId {
        DeliveryId::new(written("dlv-", self.random())).expect(VALID)
    }

    fn attachment(&mut self) -> AttachmentId {
        AttachmentId::new(written("att-", self.random())).expect(VALID)
    }

    fn quote(&mut self) -> QuoteId {
        QuoteId::new(written("quo-", self.random())).expect(VALID)
    }
}

const VALID: &str = "a prefix and digits are a valid id";

/// Every bit of `random` is in the id.
fn written(prefix: &str, random: u128) -> String {
    format!("{prefix}{random:032x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(u128);

    impl IdSource for Fixed {
        fn random(&mut self) -> u128 {
            self.0
        }
    }

    #[test]
    fn an_id_says_what_it_is_for_and_holds_all_of_its_randomness() {
        let mut low = Fixed(0xa5);
        assert_eq!(
            low.principal().as_str(),
            "prn-000000000000000000000000000000a5"
        );
        assert_eq!(
            low.device().as_str(),
            "mdev-000000000000000000000000000000a5"
        );
        assert_eq!(
            Fixed(u128::MAX).invite().as_str(),
            "inv-ffffffffffffffffffffffffffffffff"
        );
        // Two that differ in their last bit, or in their first.
        for other in [0xa4, 0xa5 | 1 << 127] {
            assert_ne!(Fixed(other).principal(), low.principal());
        }
    }
}
