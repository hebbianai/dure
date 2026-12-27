//! The person's answers about folders on a server (#3460): given on the main
//! window's card or by adding a project, listed and taken back in Settings.
//!
//! No app runs there to write a provider's record. The server's backend does, and
//! goes by the signature of the one app whose key is there
//! (`hub::phone_answers`). It checks that a start waits for exactly this, and
//! judges the folder itself.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use dure_phone_hub::signed_answers::{
    folder_take_back_bytes, folder_trust_bytes, project_trust_bytes, TrustedFolder,
};
use dure_provider_profile::FolderTrustGrant;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Manager as _;

use super::{main_window_only, FolderQuestion};
use crate::dure_backend_transport::DureBackendTransportState;
use crate::hub::phone_answers::{answer_server, machine, SignedAnswer};
use crate::hub::{ask, BackendHubError, HostHubFailure};

/// What a server refuses with while no app's key is there.
const NO_KEY: &str = "folder_trust_no_key";

/// A server takes no answer signed before the last one it took, so one is sent
/// after another. By backend profile: one that hangs holds up no other's.
static ONE_AT_A_TIME: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>> =
    Mutex::new(BTreeMap::new());

fn answers_to(profile_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut servers = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(servers.entry(profile_id.to_owned()).or_default())
}

/// What the person answered about a folder.
#[derive(Clone)]
enum Answer {
    /// Trust, for the start of this operation.
    Give(String),
    /// Take back the trust given then.
    TakeBack(u64),
}

impl Answer {
    fn operation(&self) -> &'static str {
        match self {
            Self::Give(_) => "folder_trust.give",
            Self::TakeBack(_) => "folder_trust.take_back",
        }
    }

    /// What is signed, for the server of this ID alone.
    fn bytes(&self, folder: &FolderQuestion, server: &str, at_ms: u64) -> Vec<u8> {
        let named = TrustedFolder {
            folder: &folder.folder,
            provider: &folder.provider,
            account: folder.account.as_deref(),
        };
        match self {
            Self::Give(operation) => folder_trust_bytes(server, operation, &named, at_ms),
            Self::TakeBack(given) => folder_take_back_bytes(server, &named, *given, at_ms),
        }
    }

    fn request(&self, folder: &FolderQuestion, signed: &SignedAnswer) -> Value {
        let mut body = json!({
            "folder": folder.folder,
            "providerId": folder.provider,
            "account": folder.account,
            "signed": signed,
        });
        match self {
            Self::Give(operation) => body["operationId"] = json!(operation),
            Self::TakeBack(given) => body["givenAtMs"] = json!(given),
        }
        body
    }

    /// Signs it for the server that `profile_id` reaches, and sends it, while
    /// the person may answer so (`may`).
    async fn send<R: tauri::Runtime>(
        self,
        app: &tauri::AppHandle<R>,
        (profile_id, replace): (&str, bool),
        folder: FolderQuestion,
        may: impl Fn() -> Result<(), HostHubFailure>,
    ) -> Result<(), HostHubFailure> {
        let (answer, about) = (self.clone(), folder.clone());
        let bytes = move |server: &str, at_ms| answer.bytes(&about, server, at_ms);
        let request = |signed: &SignedAnswer| self.request(&folder, signed);
        let server = (profile_id, replace);
        send_signed(app, server, self.operation(), may, bytes, request).await
    }
}

/// Signs `bytes` for the server that `profile_id` reaches, and sends it the
/// `operation` that `request` makes of the signature. With `replace`, the person
/// read that the server goes by another app, and chose this one instead.
async fn send_signed<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    (profile_id, replace): (&str, bool),
    operation: &'static str,
    may: impl Fn() -> Result<(), HostHubFailure>,
    bytes: impl Fn(&str, u64) -> Vec<u8> + Clone + Send + 'static,
    request: impl Fn(&SignedAnswer) -> Value,
) -> Result<(), HostHubFailure> {
    let answers = answers_to(profile_id);
    let _one = answers.lock().await;
    let machine = machine(app, profile_id).await?;
    let send = |signed| {
        let (machine, body) = (&machine, request(&signed));
        async move {
            ask::<Value>(&machine, operation, body).await?;
            Ok(())
        }
    };
    let server = (profile_id, &machine);
    answer_server(app, server, (replace, NO_KEY), may, bytes, send).await
}

/// The person is at the main window, which took the answer.
fn at_the_window() -> Result<(), HostHubFailure> {
    Ok(())
}

/// The person pressed Trust for the start `operation_id` on that server, on their
/// own paired phone. A server that goes by another app refuses it: only the main
/// window's card can replace that one.
pub(super) async fn give_from_phone<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile_id: &str,
    operation_id: &str,
    question: FolderQuestion,
    may: impl Fn() -> Result<(), HostHubFailure>,
) -> Result<(), HostHubFailure> {
    Answer::Give(operation_id.to_owned())
        .send(app, (profile_id, false), question, may)
        .await
}

fn elsewhere(why: String) -> HostHubFailure {
    HostHubFailure::new("full_window_required", why)
}

/// The person pressed Trust for the start `operation_id` on that server.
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
    Answer::Give(operation_id)
        .send(app, (&profile_id, replace), question, at_the_window)
        .await
}

fn projects_request(folders: &[String], signed: &SignedAnswer) -> Value {
    json!({ "folders": folders, "signed": signed })
}

/// The person added the projects at `folders` on that server, or chose them
/// from those they added before (#4448). The server judges each folder itself.
#[tauri::command]
pub(crate) async fn server_projects_trust<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    folders: Vec<String>,
    replace: bool,
) -> Result<(), HostHubFailure> {
    main_window_only(&window, "server_projects_trust").map_err(elsewhere)?;
    let chosen = folders.clone();
    send_signed(
        window.app_handle(),
        (&profile_id, replace),
        "folder_trust.give_projects",
        at_the_window,
        move |server, at_ms| project_trust_bytes(server, &chosen, at_ms),
        |signed| projects_request(&folders, signed),
    )
    .await
}

/// The answers whose trust still stands on that server, oldest first. None:
/// it takes no answers yet, as its profile says before it is asked.
#[tauri::command]
pub(crate) async fn server_folder_trust_given(
    backends: tauri::State<'_, DureBackendTransportState>,
    profile_id: String,
) -> Result<Option<Vec<FolderTrustGrant>>, HostHubFailure> {
    #[derive(Deserialize)]
    struct Given {
        grants: Vec<FolderTrustGrant>,
    }
    let body = json!({ "schemaVersion": 1 });
    let given = backends
        .request_result(&profile_id, "folder_trust.given", body, None)
        .await;
    let given = match given {
        Ok(given) => given,
        Err(error) if error.code() == "backend_transport_capability_missing" => return Ok(None),
        Err(error) => return Err(BackendHubError::from_transport(&error).into()),
    };
    let given: Given = serde_json::from_value(given)
        .map_err(|error| HostHubFailure::new("phone_hub_answer_invalid", error.to_string()))?;
    Ok(Some(given.grants))
}

/// Takes one of them back there.
#[tauri::command]
pub(crate) async fn server_folder_trust_take_back<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    grant: FolderTrustGrant,
    replace: bool,
) -> Result<(), HostHubFailure> {
    main_window_only(&window, "server_folder_trust_take_back").map_err(elsewhere)?;
    let folder = FolderQuestion {
        folder: grant.folder,
        provider: grant.provider,
        account: grant.account,
    };
    let app = window.app_handle();
    Answer::TakeBack(grant.at_ms)
        .send(app, (&profile_id, replace), folder, at_the_window)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server makes the same bytes of what the request names.
    #[test]
    fn each_answer_is_signed_and_sent_as_what_it_is() {
        let question = FolderQuestion {
            folder: "/srv/cedar".into(),
            provider: "codex".into(),
            account: Some("work".into()),
        };
        let named = TrustedFolder {
            folder: "/srv/cedar",
            provider: "codex",
            account: Some("work"),
        };
        let signed = SignedAnswer {
            at_ms: 9,
            key: "key".into(),
            signature: "signature".into(),
        };
        let mut body = json!({
            "folder": "/srv/cedar",
            "providerId": "codex",
            "account": "work",
            "signed": { "atMs": 9, "key": "key", "signature": "signature" },
        });
        let give = Answer::Give("start".into());
        assert_eq!(give.operation(), "folder_trust.give");
        assert_eq!(
            give.bytes(&question, "data", 9),
            folder_trust_bytes("data", "start", &named, 9)
        );
        body["operationId"] = json!("start");
        assert_eq!(give.request(&question, &signed), body);

        let back = Answer::TakeBack(5);
        assert_eq!(back.operation(), "folder_trust.take_back");
        assert_eq!(
            back.bytes(&question, "data", 9),
            folder_take_back_bytes("data", &named, 5, 9)
        );
        body.as_object_mut().unwrap().remove("operationId");
        body["givenAtMs"] = json!(5);
        assert_eq!(back.request(&question, &signed), body);

        // Of a project the server takes the folder alone.
        let projects = projects_request(&["/srv/cedar".into()], &signed);
        assert_eq!(
            projects,
            json!({ "folders": ["/srv/cedar"], "signed": body["signed"] })
        );
    }
}
