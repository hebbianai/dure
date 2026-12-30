use super::*;

#[tokio::test]
async fn work_levels_require_storage_support_and_report_the_current_document_on_conflict() {
    let (_root, state) = goal_runtime_fixture().await;
    let mut request = orchestration_backend_request(&state, "levels", "", Value::Null);
    request.operation = crate::work_levels::GET.into();
    request.body = json!({"schemaVersion":1});
    assert_eq!(
        dispatch(&state, &request).await.unwrap_err().code,
        "backend_capability_required"
    );
    request.expected.required_capabilities = vec![crate::work_levels::CAPABILITY.into()];
    let original = dispatch(&state, &request).await.unwrap();
    assert_eq!(original["document"]["levels"], json!({}));
    assert_eq!(original["document"]["levelRevisions"]["hard"], 0);
    request.body["level"] = json!("hard");
    assert_eq!(
        dispatch(&state, &request).await.unwrap_err().code,
        "request_invalid"
    );
    request.operation = crate::work_levels::PUT.into();
    request.body = json!({
        "schemaVersion":1, "level":"hard","expectedRevision":0,
        "change":{"kind":"set","choices":[]}
    });
    let mut incomplete = request.clone();
    incomplete.body["change"] = json!({"kind":"set"});
    assert_eq!(
        dispatch(&state, &incomplete).await.unwrap_err().code,
        "request_invalid"
    );
    let saved = dispatch(&state, &request).await.unwrap();
    assert_eq!(saved["conflict"], false);
    assert_eq!(saved["document"]["levels"]["hard"], json!([]));
    assert_eq!(saved["document"]["levelRevisions"]["hard"], 1);
    request.body["level"] = json!("easy");
    let stale = dispatch(&state, &request).await.unwrap();
    assert_eq!(stale["conflict"], true);
    assert_eq!(stale["document"], saved["document"]);
    request.body["level"] = json!("future");
    assert_eq!(
        dispatch(&state, &request).await.unwrap_err().code,
        "request_invalid"
    );
    request.body["level"] = json!("hard");
    request.body["expectedRevision"] = json!(1);
    request.body["change"] = json!({"kind":"reset"});
    let reset = dispatch(&state, &request).await.unwrap();
    assert_eq!(reset["document"]["levels"], json!({}));
    assert_eq!(reset["document"]["levelRevisions"]["hard"], 2);
}
