//! The existing delivery records behind a page the personal workspace
//! authorized. Inbox progress and reply correlation share these identities.

use dure_team::conversation::Delivery;
use dure_team::id::ResourceId;

use super::{Opened, PersonalError};

impl Opened {
    pub(crate) async fn message_deliveries(
        &self,
        conversation: ResourceId,
        seqs: Vec<u64>,
    ) -> Result<Vec<Delivery>, PersonalError> {
        self.store
            .message_deliveries(conversation, seqs)
            .await
            .map_err(PersonalError::Store)
    }
}
