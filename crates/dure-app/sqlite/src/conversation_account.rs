//! Whether Dure moved a provider conversation to another account.

use dure_app::{
    AgentExecutionProfileV1, AgentRuntimeTransitionRecordV1, AgentSpawnJournalReceiptV1,
    DomainStoreErrorV1, ProviderIdV1,
};
use serde::de::DeserializeOwned;

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

const COMMITTED_TRANSITIONS: &str = "SELECT record_json FROM agent_runtime_transitions \
    WHERE state = 'committed' \
    AND json_extract(record_json, '$.intent.providerConversationRef') = ?1";
const SPAWNS: &str = "SELECT receipt_json FROM agent_spawn_receipts \
    WHERE json_extract(receipt_json, '$.plan.request.providerConversationRef') = ?1";

impl SqliteDomainStore {
    /// A committed transition resumed the conversation on another account, or
    /// an Agent was started on it with a chosen account.
    ///
    /// The conversation is the key, not the Agent's current selection. A
    /// provider can keep the account a conversation began on as its owner
    /// through every later launch (Claude Code does), and a resume or a rehost
    /// replaces the selection without a transition of its own. This reads
    /// every transition and spawn, so ask it for a launch, not for a view.
    pub async fn conversation_moved_account(
        &self,
        provider_id: &ProviderIdV1,
        conversation: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let transitions: Vec<AgentRuntimeTransitionRecordV1> =
            self.records_of(COMMITTED_TRANSITIONS, conversation).await?;
        // A move to another provider (#2857) resumes no conversation there.
        if transitions.iter().any(|transition| {
            transition.intent.target_provider_id() == provider_id
                && transition.intent.moves_account()
        }) {
            return Ok(true);
        }
        let spawns: Vec<AgentSpawnJournalReceiptV1> = self.records_of(SPAWNS, conversation).await?;
        Ok(spawns.iter().any(|spawn| {
            &spawn.plan.request.provider_id == provider_id
                && spawn.plan.request.resumes_on_chosen_account()
        }))
    }

    /// The accounts Dure switched a conversation away from, each once. As
    /// [`Self::conversation_moved_account`], this reads every transition.
    pub async fn accounts_conversation_left(
        &self,
        provider_id: &ProviderIdV1,
        conversation: &str,
    ) -> Result<Vec<AgentExecutionProfileV1>, DomainStoreErrorV1> {
        let transitions: Vec<AgentRuntimeTransitionRecordV1> =
            self.records_of(COMMITTED_TRANSITIONS, conversation).await?;
        let mut left: Vec<AgentExecutionProfileV1> = Vec::new();
        for transition in transitions {
            let source = &transition.intent.source;
            if transition.intent.moves_account()
                && &source.provider_id == provider_id
                && left
                    .iter()
                    .all(|one| one.reference_id() != source.execution_profile.reference_id())
            {
                left.push(source.execution_profile.clone());
            }
        }
        Ok(left)
    }

    async fn records_of<T: DeserializeOwned>(
        &self,
        query: &'static str,
        conversation: &str,
    ) -> Result<Vec<T>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(query)
            .bind(conversation)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_conversation_account", error))?
            .iter()
            .map(|record| {
                serde_json::from_str(record)
                    .map_err(|error| serialization("conversation account", error))
            })
            .collect()
    }
}
