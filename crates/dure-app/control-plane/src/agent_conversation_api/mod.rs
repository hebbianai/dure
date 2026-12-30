pub use dure_provider_runtime::agent_conversation_api::*;
mod subscription;
pub(crate) use subscription::{
    handle_subscription, project_hints, serve_persistent_with_slots, serve_subscription,
    write_subscription_event,
};

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, BufReader};

    use super::subscription::write_persistent_frame;
    use crate::{BACKEND_RESPONSE_KIND, MAX_RESPONSE_BYTES};

    #[tokio::test]
    async fn subscription_initial_snapshot_can_exceed_the_request_frame_limit() {
        let (writer, reader) = crate::fixture_stream::pair().await;
        let response = json!({
            "schemaVersion": 1,
            "kind": BACKEND_RESPONSE_KIND,
            "result": { "read": "x".repeat(crate::MAX_REQUEST_BYTES as usize) },
        });
        let expected = serde_json::to_vec(&response).unwrap();
        assert!(expected.len() as u64 > crate::MAX_REQUEST_BYTES);
        assert!(expected.len() as u64 <= MAX_RESPONSE_BYTES);
        let mut reader = BufReader::new(reader);
        let mut received = Vec::new();

        let write = async move {
            let mut writer = writer;
            write_persistent_frame(&mut writer, &response).await
        };
        let (written, read) = tokio::join!(write, reader.read_until(b'\n', &mut received));

        written.expect("a valid backend response must retain its frame");
        assert_eq!(read.unwrap(), expected.len() + 1);
        assert_eq!(received.last(), Some(&b'\n'));
        received.pop();
        assert_eq!(received, expected);
    }
}
