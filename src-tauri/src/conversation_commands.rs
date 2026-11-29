use crate::conv::transcript_follow::{
    FollowError, FollowMessage, FollowPage, FollowedConversation,
};
use crate::{accounts, conv, remote_accounts, ssh};
use tauri::ipc::Channel;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversationCredentialProfile {
    reference_id: String,
    directory: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderConversationMetadataTarget {
    provider: String,
    conversation_id: String,
    cwd: String,
    credential_profile: Option<ConversationCredentialProfile>,
    /// Remote change token from the previous observation; the local reader
    /// keeps its own file stamps and ignores it.
    #[serde(default)]
    observed: Option<String>,
}

const MAX_PROVIDER_CONVERSATION_METADATA_TARGETS: usize = 128;

/// Batch exact active-conversation metadata lookups. One request replaces
/// per-pane history scans; positional results keep frontend Agent ids out of
/// this provider/filesystem adapter.
#[tauri::command(async)]
pub(crate) async fn provider_conversation_metadata(
    targets: Vec<ProviderConversationMetadataTarget>,
) -> Result<Vec<Option<conv::presentation_metadata::Metadata>>, String> {
    if targets.len() > MAX_PROVIDER_CONVERSATION_METADATA_TARGETS {
        return Err("provider conversation metadata target limit exceeded".to_string());
    }
    let home = conv::conversation_home()?;
    let sqlite_root = std::env::var_os("CODEX_SQLITE_HOME")
        .filter(|value| !value.is_empty()).map(std::path::PathBuf::from);
    let targets = tauri::async_runtime::spawn_blocking(move || {
        targets
            .into_iter()
            .map(|target| {
                let root = match target.credential_profile {
                    Some(profile) => accounts::resolve_account_profile_directory(
                        &target.provider,
                        home.to_string_lossy().as_ref(),
                        &profile.reference_id,
                        &profile.directory,
                    )
                    .ok()?,
                    None => home.join(format!(".{}", target.provider)),
                };
                Some(conv::presentation_metadata::MetadataTarget {
                    provider: target.provider,
                    conversation_id: target.conversation_id,
                    cwd: target.cwd,
                    root,
                })
            })
            .collect()
    })
    .await
    .map_err(|error| format!("provider metadata profile resolution failed: {error}"))?;
    conv::presentation_metadata::read_batch(targets, sqlite_root).await
}

/// Batch the same exact metadata lookups on one registered SSH host. Only the
/// reviewed relative profile root crosses the SSH boundary; a target whose
/// profile fails that review is reported as unobserved, like a local target
/// whose account cannot be resolved.
#[tauri::command(async)]
pub(crate) async fn ssh_provider_conversation_metadata(
    opts: ssh::SshOptions,
    targets: Vec<ProviderConversationMetadataTarget>,
) -> Result<Vec<Option<conv::remote_presentation_metadata::RemoteMetadata>>, String> {
    if targets.len() > MAX_PROVIDER_CONVERSATION_METADATA_TARGETS {
        return Err("provider conversation metadata target limit exceeded".to_string());
    }
    let targets = targets
        .into_iter()
        .map(|target| {
            let profile_directory = match target.credential_profile {
                Some(profile) => {
                    remote_accounts::validate_remote_directory(
                        &target.provider,
                        &profile.directory,
                    )
                    .ok()?;
                    Some(profile.directory)
                }
                None => None,
            };
            Some(conv::remote_presentation_metadata::RemoteTarget {
                provider: target.provider,
                conversation_id: target.conversation_id,
                cwd: target.cwd,
                profile_directory,
                observed: target.observed,
            })
        })
        .collect::<Vec<_>>();
    let expected = targets.len();
    let request = conv::remote_presentation_metadata::remote_read_request(&targets)?;
    let command = conv::remote_presentation_metadata::remote_read_command();
    let output = tauri::async_runtime::spawn_blocking(move || {
        ssh::exec_once_with_stdin(&opts, &command, Some(request.as_str()))
    })
    .await
    .map_err(|error| format!("remote provider conversation metadata task failed: {error}"))??;
    conv::remote_presentation_metadata::parse_remote_read_output(&output.stdout, expected)
}

/// List provider-owned conversations for one local workspace and committed
/// credential profile. The account registry path is normalized once here.
#[tauri::command(async)]
pub(crate) fn list_conversations(
    cwd: String,
    provider: String,
    credential_profile: Option<ConversationCredentialProfile>,
) -> Result<Vec<conv::Conversation>, String> {
    let profile_root = credential_profile
        .map(|profile| {
            let home = conv::conversation_home()?;
            accounts::resolve_account_profile_directory(
                &provider,
                home.to_string_lossy().as_ref(),
                &profile.reference_id,
                &profile.directory,
            )
        })
        .transpose()?;
    conv::list(&cwd, &provider, profile_root.as_deref())
}

/// List provider-owned recent records from all local profiles.
#[tauri::command(async)]
pub(crate) async fn list_provider_conversations() -> Vec<conv::ProviderConversationRecord> {
    conv::list_global().await
}

/// Read one exact provider-owned transcript into the provider-neutral entry
/// shape shared by pane copy and the local CLI server. `include_tools` adds
/// the tool calls between the messages (`tools`) for the conversation view;
/// the entries are the same either way. With tools, the answer names where
/// older records begin (`olderCursor`) and where newer ones will
/// (`newerCursor`): `before` reads the older page that ends at the one,
/// `after` what the provider appended since the other.
#[tauri::command(async)]
pub(crate) async fn read_provider_conversation_transcript(
    provider: String,
    conversation_id: String,
    include_tools: Option<bool>,
    before: Option<u64>,
    after: Option<conv::NewerCursor>,
) -> Result<conv::ProviderConversationActivity, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let page = match (before, after) {
            (None, None) => conv::ActivityPage::Newest,
            (Some(before), None) => conv::ActivityPage::Before(before),
            (None, Some(after)) => conv::ActivityPage::After(after),
            (Some(_), Some(_)) => {
                return Err("a transcript page reads before or after a cursor".to_string());
            }
        };
        if include_tools == Some(true) {
            conv::transcript_activity_any_account(&provider, &conversation_id, page)
        } else if page != conv::ActivityPage::Newest {
            Err("a transcript page needs the tool read".to_string())
        } else {
            conv::transcript_any_account(&provider, &conversation_id).map(|transcript| {
                conv::ProviderConversationActivity {
                    transcript,
                    tools: Vec::new(),
                    older_cursor: None,
                    newer_cursor: None,
                    size: None,
                    results: Vec::new(),
                }
            })
        }
    })
    .await
    .map_err(|error| format!("provider transcript task failed: {error}"))?
}

/// The bytes of the images one person's message holds, which a transcript
/// read referenced (its attachments' `record`), for the conversation view to
/// show while the message is on screen: the record is read and parsed once
/// for all of them, from the file the transcript is read from, bounded
/// (`dure_provider_transcript::transcript_record_images`). Each image is in
/// its place, or `null` when it cannot be shown.
#[tauri::command(async)]
pub(crate) async fn read_provider_transcript_images(
    provider: String,
    conversation_id: String,
    record: u64,
) -> Result<Vec<Option<dure_provider_profile::transcript::TranscriptImage>>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = conv::transcript_file_any_account(&provider, &conversation_id)?;
        dure_provider_profile::transcript::transcript_record_images(&path, &provider, record)
    })
    .await
    .map_err(|error| format!("provider transcript images task failed: {error}"))?
}

/// Follow one exact provider-owned transcript while a conversation view
/// shows it (see `conv::transcript_follow`): after each write to its file,
/// `on_message` receives `changed` and the view reads from its
/// `newerCursor`; `replaced` asks for a whole read and `ended` says nothing
/// more comes. The follow belongs to the calling window's page (`page`, from
/// `transcript_follow_page`), which ends it by reloading, or its window by
/// closing, or sooner `unfollow_provider_conversation_transcript`. A
/// transcript only read whole (Pi's) is not followed; one its provider has
/// not written yet is `transcript_follow_not_found`.
#[tauri::command(async)]
pub(crate) async fn follow_provider_conversation_transcript(
    window: tauri::WebviewWindow,
    page: u64,
    provider: String,
    conversation_id: String,
    on_message: Channel<FollowMessage>,
) -> Result<u64, FollowError> {
    let page = FollowPage {
        window: window.label().to_string(),
        generation: page,
    };
    tauri::async_runtime::spawn_blocking(move || {
        if !dure_provider_profile::transcript::reads_appended(&provider) {
            return Err(FollowError::new(
                "transcript_follow_unsupported",
                "this provider's transcript is only read whole",
            ));
        }
        let path = conv::transcript_file_any_account(&provider, &conversation_id)
            .and_then(|path| std::fs::canonicalize(path).map_err(|error| error.to_string()))
            .map_err(|message| FollowError::new("transcript_follow_not_found", message))?;
        conv::transcript_follow::follow(
            path,
            FollowedConversation {
                provider,
                conversation_id,
            },
            page,
            on_message,
        )
    })
    .await
    .map_err(|error| FollowError::new("transcript_follow_unavailable", error.to_string()))?
}

/// The calling window's page generation, which its follows carry: one asked
/// for by a page that has since reloaded is refused.
#[tauri::command(async)]
pub(crate) async fn transcript_follow_page(
    window: tauri::WebviewWindow,
) -> Result<u64, FollowError> {
    let window = window.label().to_string();
    tauri::async_runtime::spawn_blocking(move || conv::transcript_follow::page_generation(&window))
        .await
        .map_err(|error| FollowError::new("transcript_follow_unavailable", error.to_string()))?
}

#[tauri::command(async)]
pub(crate) async fn unfollow_provider_conversation_transcript(
    window: tauri::WebviewWindow,
    follow_id: u64,
) {
    conv::transcript_follow::unfollow(window.label(), follow_id);
}

/// The running background work of one local managed agent session, as the
/// chat view's line above the composer shows it. The desktop decides it from
/// the provider's records behind the Host's facts (`hub::conversation`).
#[tauri::command(async)]
pub(crate) async fn read_agent_background_work(
    workspace_id: String,
    session_id: String,
) -> Result<dure_provider_profile::background_work::BackgroundWorkList, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::hub::conversation::LocalConversations::background_work(&workspace_id, &session_id)
            .map_err(|(_, detail)| detail)
    })
    .await
    .map_err(|error| format!("background work task failed: {error}"))?
}

/// List provider-owned recent records on one registered SSH host.
#[tauri::command(async)]
pub(crate) async fn list_remote_provider_conversations(
    host_id: String,
    opts: ssh::SshOptions,
) -> Result<Vec<conv::ProviderConversationRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || conv::list_remote(&host_id, &opts))
        .await
        .map_err(|error| format!("remote provider history task failed: {error}"))?
}

/// List provider-owned conversations for one remote workspace. Only the
/// reviewed relative profile root crosses the SSH boundary.
#[tauri::command(async)]
pub(crate) fn ssh_list_conversations(
    opts: Option<ssh::SshOptions>,
    cwd: String,
    provider: String,
    credential_profile: Option<ConversationCredentialProfile>,
) -> Result<Vec<conv::Conversation>, String> {
    let profile_directory = match credential_profile {
        Some(profile) => {
            remote_accounts::validate_remote_directory(&provider, &profile.directory)?;
            Some(profile.directory)
        }
        None => None,
    };
    let command = conv::remote_list_command(&cwd, &provider, profile_directory.as_deref())?;
    let output = match opts {
        Some(opts) => ssh::exec_once(&opts, &command)?.stdout,
        None => return Err("ssh session or connection options are required".to_string()),
    };
    serde_json::from_str(output.trim())
        .map_err(|error| format!("conversation list parse failed: {error}"))
}
