//! The person's answers about folders on a server (#3460): given on the main
//! window's card, listed and taken back in Settings.
//!
//! No app runs there to write a provider's record. The server's backend does, and
//! goes by the signature of the one app whose key is there
//! (`hub::phone_answers`). It checks that a start waits for exactly this, and
//! judges the folder itself.

use dure_phone_hub::signed_answers::{folder_take_back_bytes, folder_trust_bytes, TrustedFolder};
use dure_provider_profile::FolderTrustGrant;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Manager as _;

use super::{main_window_only, FolderQuestion};
use crate::dure_backend_transport::OneMachine;
use crate::hub::phone_answers::{answer_server, machine, SignedAnswer};
use crate::hub::{ask, HostHubFailure};

/// What a server refuses with while no app's key is there.
const NO_KEY: &str = "folder_trust_no_key";

/// A server takes no answer signed before the last one it took, so one is sent
/// after another.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The server's own ID, which an answer is signed for.
async fn server_id(machine: &OneMachine) -> Result<String, HostHubFailure> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Scope {
        scope_id: String,
    }
    let scope: Scope = ask(&machine, "backend.scope", json!({})).await?;
    Ok(scope.scope_id)
}

fn named(folder: &FolderQuestion) -> TrustedFolder<'_> {
    TrustedFolder {
        folder: &folder.folder,
        provider: &folder.provider,
        account: folder.account.as_deref(),
    }
}

/// The request that carries `signed` about `folder`, with what else it names.
fn request(folder: &FolderQuestion, signed: &SignedAnswer, about: Value) -> Value {
    let mut body = json!({
        "folder": folder.folder,
        "providerId": folder.provider,
        "account": folder.account,
        "signed": signed,
    });
    if let (Some(body), Value::Object(about)) = (body.as_object_mut(), about) {
        body.extend(about);
    }
    body
}

fn elsewhere(why: String) -> HostHubFailure {
    HostHubFailure::new("full_window_required", why)
}

/// The person pressed Trust for the start `operation_id` on the server that
/// `profile_id` reaches. With `replace`, the card said that the server goes by
/// another app, and they chose this one instead.
#[tauri::command]
pub(crate) async fn server_folder_trust_give<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    operation_id: String,
    question: FolderQuestion,
    replace: bool,
) -> Result<(), HostHubFailure> {
    main_window_only(&window, "server_folder_trust_give").map_err(elsewhere)?;
    let app = window.app_handle();
    let _one = ONE_AT_A_TIME.lock().await;
    let machine = machine(app, &profile_id).await?;
    let server = server_id(&machine).await?;
    let (operation, folder) = (operation_id.clone(), question.clone());
    let bytes = move |at_ms| folder_trust_bytes(&server, &operation, &named(&folder), at_ms);
    answer_server(app, &machine, (replace, NO_KEY), bytes, |signed| {
        let body = request(&question, &signed, json!({ "operationId": operation_id }));
        let machine = &machine;
        async move {
            ask::<Value>(&machine, "folder_trust.give", body).await?;
            Ok(())
        }
    })
    .await
}

/// The answers whose trust still stands on that server, oldest first. None:
/// it takes no answers yet.
#[tauri::command]
pub(crate) async fn server_folder_trust_given<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    profile_id: String,
) -> Result<Option<Vec<FolderTrustGrant>>, HostHubFailure> {
    #[derive(Deserialize)]
    struct Given {
        grants: Vec<FolderTrustGrant>,
    }
    let machine = machine(&app, &profile_id).await?;
    match ask::<Given>(&&machine, "folder_trust.given", json!({})).await {
        Ok(given) => Ok(Some(given.grants)),
        Err(error) if error.wire_code() == "backend_transport_capability_missing" => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Takes one of them back there.
#[tauri::command]
pub(crate) async fn server_folder_trust_take_back<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    grant: FolderTrustGrant,
) -> Result<(), HostHubFailure> {
    main_window_only(&window, "server_folder_trust_take_back").map_err(elsewhere)?;
    let app = window.app_handle();
    let _one = ONE_AT_A_TIME.lock().await;
    let machine = machine(app, &profile_id).await?;
    let server = server_id(&machine).await?;
    let given_at_ms = grant.at_ms;
    let folder = FolderQuestion {
        folder: grant.folder,
        provider: grant.provider,
        account: grant.account,
    };
    let taken = folder.clone();
    let bytes = move |at_ms| folder_take_back_bytes(&server, &named(&taken), given_at_ms, at_ms);
    answer_server(app, &machine, (false, NO_KEY), bytes, |signed| {
        let body = request(&folder, &signed, json!({ "givenAtMs": given_at_ms }));
        let machine = &machine;
        async move {
            ask::<Value>(&machine, "folder_trust.take_back", body).await?;
            Ok(())
        }
    })
    .await
}
