//! Tells a structured runtime's managed Hmux session which provider
//! conversation it runs.
//!
//! Until a managed session knows its conversation, Hmux files any provider
//! exit as one "before conversation identity". A structured runtime creates
//! its relay session before the provider names a new conversation, so the
//! runtime reports the name to that exact session generation once the
//! conversation's timeline records it.

use std::sync::Mutex;

use hmux_client::{ClientError, ManagedAgentStateReporter, SessionDescriptor};

/// Told each provider conversation that a runtime's timeline records.
pub trait ProviderConversationObserver: Send + Sync {
    fn conversation_recorded(&self, provider_conversation_ref: &str);
}

/// Reports each conversation once to one exact managed session generation,
/// off the caller's task: timeline ingestion never waits on Hmux.
pub(crate) struct ManagedSessionConversationReporter {
    reporter: ManagedAgentStateReporter,
    session: SessionDescriptor,
    reported: Mutex<Option<String>>,
}

impl ManagedSessionConversationReporter {
    pub(crate) fn new(reporter: ManagedAgentStateReporter, session: SessionDescriptor) -> Self {
        Self {
            reporter,
            session,
            reported: Mutex::new(None),
        }
    }
}

impl ProviderConversationObserver for ManagedSessionConversationReporter {
    fn conversation_recorded(&self, provider_conversation_ref: &str) {
        {
            let Ok(mut reported) = self.reported.lock() else {
                return;
            };
            if reported.as_deref() == Some(provider_conversation_ref) {
                return;
            }
            *reported = Some(provider_conversation_ref.to_owned());
        }
        let reporter = self.reporter.clone();
        let session = self.session.clone();
        let conversation = provider_conversation_ref.to_owned();
        tokio::task::spawn_blocking(move || {
            match reporter.establish_conversation_identity(&session, &conversation) {
                // A provider that already exited was filed when it exited.
                Ok(_) => {}
                // A Host that predates identity-only reports keeps filing
                // exits as it always has.
                Err(ClientError::MissingCapability { .. }) => {}
                Err(error) => eprintln!(
                    "dure-control-plane: managed session conversation report failed: {}",
                    error.code()
                ),
            }
        });
    }
}
