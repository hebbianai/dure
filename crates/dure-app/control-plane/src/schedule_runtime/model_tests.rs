use super::*;
use crate::service_fixture::fixture;
use crate::workflow_tests::schedule_runtime_tests::prepare_project;
use crate::{provider_extension, schedule_runtime};

fn schedule_model_body(provider: &str) -> Value {
    json!({
        "schemaVersion": 1, "scheduleId": "configured", "expectedRevision": 0,
        "idempotencyKey": "configured-create", "name": "Review", "enabled": true,
        "expression": "* * * * *", "timezone": "UTC",
        "runTemplate": { "projectId": "project-1", "providerId": provider,
                         "prompt": "review", "model": "other" }
    })
}

#[tokio::test]
async fn unsupported_schedule_models_can_be_kept_on_rename_or_pause_but_not_enabled_or_changed() {
    for provider in ["amp", "continue"] {
        let (root, state, _, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        let form = schedule_runtime::ScheduleForm::default();
        let mut body = schedule_model_body(provider);
        // An older writer could save this model. Both clients echo it on edits.
        let request: SchedulePutRequestV1 = serde_json::from_value(body.clone()).unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        for (revision, name, enabled) in [
            (1, "Renamed", true),
            (2, "Renamed", false),
            (3, "Paused review", false),
        ] {
            body["expectedRevision"] = json!(revision);
            body["idempotencyKey"] = json!(format!("edit-{revision}"));
            body["enabled"] = json!(enabled);
            body["name"] = json!(name);
            let saved = schedule_runtime::invoke(&state, form, "schedule.put", &body)
                .await
                .unwrap();
            assert_eq!(saved["schedule"]["name"], name);
            assert_eq!(saved["schedule"]["enabled"], enabled);
            assert_eq!(saved["schedule"]["runTemplate"]["model"], "other");
        }
        body["expectedRevision"] = json!(4);
        for (key, enabled, model) in [("enable", true, "other"), ("change", false, "new")] {
            let mut edit = body.clone();
            edit["idempotencyKey"] = json!(key);
            edit["enabled"] = json!(enabled);
            edit["runTemplate"]["model"] = json!(model);
            let error = schedule_runtime::invoke(&state, form, "schedule.put", &edit)
                .await
                .unwrap_err();
            assert_eq!(
                error.code, "model_selection_unsupported",
                "{provider} {key}"
            );
        }
        schedule_runtime::invoke(
            &state,
            form,
            "schedule.delete",
            &json!({
                "schemaVersion": 1, "scheduleId": "configured", "expectedRevision": 4,
                "idempotencyKey": "delete"
            }),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn schedule_model_is_checked_on_create_even_when_disabled() {
    for provider in ["amp", "continue", "opencode"] {
        let (root, state, _, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        let form = schedule_runtime::ScheduleForm::default();
        let mut body = schedule_model_body(provider);
        body["enabled"] = json!(false);
        let result = schedule_runtime::invoke(&state, form, "schedule.put", &body).await;
        if provider == "opencode" {
            result.unwrap(); // A fresh launch accepts a model even when resume does not.
        } else {
            assert_eq!(
                result.unwrap_err().code,
                "model_selection_unsupported",
                "{provider}"
            );
            body["runTemplate"]["model"] = Value::Null;
            schedule_runtime::invoke(&state, form, "schedule.put", &body)
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn legacy_schedule_model_failure_keeps_the_preflight_reason() {
    for provider in ["amp", "continue"] {
        let (root, mut state, launcher, _) = fixture(vec![]).await;
        prepare_project(&root, &state).await;
        state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
            provider,
            &crate::fixture_programs::absolute("/bin/true"),
            false,
        ));
        let request: SchedulePutRequestV1 =
            serde_json::from_value(schedule_model_body(provider)).unwrap();
        state.store.put_schedule(&request, 60_000).await.unwrap();
        schedule_runtime::tick(&state, 120_000).await.unwrap();
        let rows = state.store.schedule_occurrences(None, 1).await.unwrap();
        assert_eq!(
            rows[0].error_code.as_deref(),
            Some("model_selection_unsupported"),
            "{provider}"
        );
        assert!(launcher.requests().is_empty());
    }
}
