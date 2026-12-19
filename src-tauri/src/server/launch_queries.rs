//! The main page publishes its decisions for new Runs. Nothing here survives
//! that page, and the selected backend still resolves each login at launch.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dure_app::{AgentExecutionProfileV1, AgentInteractionProfileV1, ProviderCredentialProfileV1};
use dure_app_protocol::{valid_backend_profile_id, validate_domain_id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, Runtime, State, Webview};

use crate::dure_backend_transport::{
    app_root, dure_backend_route_assert, DureBackendRouteV1, DureBackendTransportState,
};
use crate::full_window::{caller, MAIN_WINDOW_LABEL};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Registration {
    provider_id: String,
    reference_id: String,
    profile_directory_name: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Decision {
    Default,
    Register { registration: Registration },
    Refuse { message: String },
}

#[derive(Deserialize)]
struct Accounts {
    active: Decision,
    named: HashMap<String, Decision>,
    missing: Decision,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchAnswers {
    providers: HashMap<String, Accounts>,
    extension: Accounts,
    interaction_preference: Option<AgentInteractionProfileV1>,
}

#[derive(Default)]
pub(crate) struct Published(Mutex<Option<LaunchAnswers>>);

#[tauri::command]
pub(crate) fn cli_publish_launch_answers<R: Runtime>(
    webview: Webview<R>,
    published: State<'_, Published>,
    answers: LaunchAnswers,
) -> Result<(), &'static str> {
    if caller(&webview).as_deref() != Some(MAIN_WINDOW_LABEL) {
        return Err("main_window_required");
    }
    *published
        .inner()
        .0
        .lock()
        .map_err(|_| "launch_answers_unavailable")? = Some(answers);
    Ok(())
}

fn clear<R: Runtime>(app: &AppHandle<R>, label: &str) {
    if label == MAIN_WINDOW_LABEL {
        if let Ok(mut answers) = app.state::<Published>().inner().0.lock() {
            *answers = None;
        }
    }
}

pub(crate) fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(Published::default())
        .plugin(
            tauri::plugin::Builder::<R>::new("cli-launch-answers")
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Started {
                        clear(webview.app_handle(), webview.label());
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                clear(window.app_handle(), window.label());
            }
        })
}

pub(super) enum Answer {
    Ready(Value),
    Register(String, Registration),
}

fn refusal(message: &str) -> Value {
    json!({"ok": false, "error": {"code": "agent_launch_account_unavailable", "message": message}})
}

fn profile_answer(profile: AgentExecutionProfileV1) -> Value {
    json!({"ok": true, "schemaVersion": 1, "executionProfile": profile})
}

impl LaunchAnswers {
    fn account(&self, params: &Value) -> Option<Answer> {
        let provider = params.get("providerId")?.as_str()?;
        let profile = params.get("backendProfileId")?.as_str()?;
        validate_domain_id(provider).ok()?;
        if !valid_backend_profile_id(profile) {
            return None;
        }
        let accounts = self.providers.get(provider).unwrap_or(&self.extension);
        let decision = match params.get("account") {
            None => &accounts.active,
            Some(Value::String(id)) if !id.is_empty() => {
                accounts.named.get(id).unwrap_or(&accounts.missing)
            }
            _ => return None,
        };
        Some(match decision {
            Decision::Default => {
                Answer::Ready(profile_answer(AgentExecutionProfileV1::ProviderDefault))
            }
            Decision::Refuse { message } => Answer::Ready(refusal(message)),
            Decision::Register { registration } => {
                Answer::Register(profile.to_owned(), registration.clone())
            }
        })
    }
}

impl Published {
    pub(super) fn answer(&self, action: &str, params: &Value) -> Option<Answer> {
        let guard = self.0.lock().ok()?;
        let answers = guard.as_ref()?;
        match action {
            "agent.launch-preference" => Some(Answer::Ready(json!({
                "ok": true, "schemaVersion": 1, "interactionPreference": answers.interaction_preference
            }))),
            "agent.launch-account" => Some(answers.account(params).unwrap_or_else(|| {
                Answer::Ready(refusal(
                    "A provider, backend profile and optional account ID are required.",
                ))
            })),
            _ => None,
        }
    }
}

impl Registration {
    fn confirm(&self, result: Value) -> Option<AgentExecutionProfileV1> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Registered {
            schema_version: u16,
            profile: ProviderCredentialProfileV1,
        }
        let Registered {
            schema_version,
            profile,
        } = serde_json::from_value(result).ok()?;
        if schema_version != 1
            || profile.validate().is_err()
            || profile.provider_id.as_str() != self.provider_id
            || profile.reference_id != self.reference_id
            || validate_domain_id(&profile.credential_generation).is_err()
        {
            return None;
        }
        Some(AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id,
            credential_generation: Some(profile.credential_generation),
        })
    }

    async fn register(
        &self,
        app: &AppHandle,
        profile_id: String,
    ) -> Result<AgentExecutionProfileV1, String> {
        let state = app.state::<DureBackendTransportState>();
        let selected = DureBackendRouteV1::Selected {
            profile_id: Some(profile_id),
        };
        let authority = dure_backend_route_assert(state.clone(), selected)
            .map_err(|error| error.message_without_route().to_owned())?;
        let route = DureBackendRouteV1::Exact { authority };
        let root = app_root().map_err(|error| error.message_without_route().to_owned())?;
        let mut body = json!(self);
        body["schemaVersion"] = json!(1);
        let response = state
            .request(
                &root,
                &route,
                "provider_credential_profile.register",
                body,
                None,
            )
            .await
            .map_err(|error| error.message_without_route().to_owned())?;
        self.confirm(response.result)
            .ok_or_else(|| "The backend did not confirm the account.".into())
    }
}

impl Answer {
    pub(super) fn respond(
        self,
        app: &AppHandle,
        request: tiny_http::Request,
        waiters: &Arc<tokio::sync::Semaphore>,
    ) {
        let send = move |result: Value| {
            let _ = request.respond(super::frontend_receipt::result_response(result));
        };
        match self {
            Self::Ready(value) => send(value),
            Self::Register(profile_id, registration) => {
                // The HTTP listener serves one request at a time. A remote
                // registration must not hold up an unrelated request.
                let Ok(permit) = waiters.clone().try_acquire_owned() else {
                    return send(super::remote_receipt_busy("agent.launch-account"));
                };
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    send(match registration.register(&app, profile_id).await {
                        Ok(profile) => profile_answer(profile),
                        Err(error) => refusal(&error),
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published() -> Published {
        let register = json!({"kind": "register", "registration": {
            "providerId": "codex", "referenceId": "work", "profileDirectoryName": "codex-work"
        }});
        let refused = json!({"kind": "refuse", "message": "Account unavailable"});
        let default = json!({"kind": "default"});
        let answers = serde_json::from_value(json!({
            "interactionPreference": "native_cli",
            "providers": {
                "codex": {
                    "active": refused, "named": {"work": register, "default": default}, "missing": refused
                }
            },
            "extension": { "active": default, "named": {"default": default}, "missing": refused }
        })).unwrap();
        Published(Mutex::new(Some(answers)))
    }

    fn ready(answer: Option<Answer>) -> Value {
        let Some(Answer::Ready(value)) = answer else {
            panic!("expected an immediate answer")
        };
        value
    }

    #[test]
    fn only_published_launch_questions_skip_page_delivery() {
        let page = Published::default();
        let preference = "agent.launch-preference";
        let account = "agent.launch-account";
        let params = json!({"providerId": "codex", "backendProfileId": "local"});
        for action in [preference, account] {
            assert!(page.answer(action, &params).is_none());
        }
        let page = published();
        assert!(page.answer("agent.run-background", &params).is_none());
        assert_eq!(
            ready(page.answer(preference, &params)),
            json!({
                "ok": true, "schemaVersion": 1, "interactionPreference": "native_cli"
            })
        );
        page.0
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .interaction_preference = None;
        assert_eq!(
            ready(page.answer(preference, &params)),
            json!({
                "ok": true, "schemaVersion": 1, "interactionPreference": null
            })
        );
        assert_eq!(
            ready(page.answer(account, &params)),
            refusal("Account unavailable")
        );
    }

    #[test]
    fn distinguishes_default_from_missing_and_invalid_accounts() {
        let page = published();
        let ask = |value| ready(page.answer("agent.launch-account", &value));
        for provider in ["codex", "extension"] {
            let mut params =
                json!({"providerId": provider, "backendProfileId": "local", "account": "default"});
            assert_eq!(
                ask(params.clone()),
                profile_answer(AgentExecutionProfileV1::ProviderDefault)
            );
            params["account"] = json!("missing");
            assert_eq!(ask(params.clone()), refusal("Account unavailable"));
            params["account"] = Value::Null;
            assert_eq!(ask(params)["ok"], false);
        }
        assert_eq!(
            ask(json!({"providerId":"codex", "backendProfileId":"!", "account":"default"}))["ok"],
            false
        );
    }

    #[test]
    fn resolves_the_current_generation_on_the_requested_profile_only() {
        let page = published();
        let params = json!({"providerId": "codex", "backendProfileId": "other", "account": "work"});
        let Some(Answer::Register(profile_id, registration)) =
            page.answer("agent.launch-account", &params)
        else {
            panic!("expected a registration")
        };
        assert_eq!(profile_id, "other");
        assert_eq!(registration.profile_directory_name, "codex-work");
        let result = |reference, generation| {
            json!({"schemaVersion": 1, "profile": {
                "schemaVersion": 1, "providerId": "codex", "referenceId": reference, "credentialGeneration": generation
            }})
        };
        for generation in ["first", "second"] {
            assert_eq!(
                registration.confirm(result("work", generation)),
                Some(AgentExecutionProfileV1::CredentialReference {
                    reference_id: "work".into(),
                    credential_generation: Some(generation.into())
                })
            );
        }
        assert!(registration.confirm(result("other", "first")).is_none());
        assert!(registration.confirm(result("work", "bad/value")).is_none());
    }
}
