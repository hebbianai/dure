use crate::OperationIdV1;

/// A start that waits for the person to trust its folder (#3460).
#[derive(Clone, Eq, PartialEq)]
pub struct HeldAgentStartV1 {
    pub operation_id: OperationIdV1,
    /// The whole path of the folder the agent would start in.
    pub folder: String,
    pub prompt: Option<String>,
    pub held_at_ms: i64,
}

/// Without the prompt, which is the person's text and belongs in no log.
impl std::fmt::Debug for HeldAgentStartV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HeldAgentStartV1")
            .field("operation_id", &self.operation_id)
            .field("folder", &self.folder)
            .field("held_at_ms", &self.held_at_ms)
            .finish_non_exhaustive()
    }
}
