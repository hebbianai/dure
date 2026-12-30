//! Optional, read-only mirror of the Codex CLI Cloud picker. Only the selected
//! login's published display names and complete configuration IDs leave here.
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use dure_provider_profile::usage_check::{
    StoredLoginStamp,
    claude::{UsageHttp, UsageHttpBody},
    credential_file_stamp, read_credential_file,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account_usage::BackendHttp;
use crate::provider_login_observation::CODEX_CREDENTIAL_FILE;

const TIMEOUT: Duration = Duration::from_secs(6);
const ENDPOINT: &str = "https://codex-cloud-backend.chatgpt.com/v2/environment-configs";
const PAGE_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Login {
    tokens: Tokens,
}

#[derive(Deserialize)]
struct Tokens {
    account_id: String,
    access_token: String,
}

pub(crate) async fn list(directory: &Path) -> Option<Vec<Value>> {
    let file = directory.join(CODEX_CREDENTIAL_FILE);
    let (login, stamp) = tokio::task::spawn_blocking({
        let file = file.clone();
        move || {
            let stamp = credential_file_stamp(&file);
            if !matches!(stamp, StoredLoginStamp::File { .. }) {
                return None;
            }
            let bytes = read_credential_file(&file).ok()??;
            Some((serde_json::from_slice::<Login>(&bytes).ok()?, stamp))
        }
    })
    .await
    .ok()??;
    if login.tokens.account_id.trim().is_empty() || login.tokens.access_token.trim().is_empty() {
        return None;
    }
    let http = BackendHttp::with_timeout(TIMEOUT);
    let items = tokio::time::timeout(TIMEOUT, published(&http, &login.tokens))
        .await
        .ok()??;
    (credential_file_stamp(&file) == stamp).then_some(items)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    data: Vec<Entry>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    name: String,
    status: String,
    latest_ready_version_id: Option<String>,
    version_revision: Option<u64>,
}

async fn published(http: &impl UsageHttp, login: &Tokens) -> Option<Vec<Value>> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for scope in ["user", "workspace"] {
        let mut cursors = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut url = reqwest::Url::parse(ENDPOINT).ok()?;
            url.query_pairs_mut().extend_pairs([
                ("scope", scope),
                ("limit", "100"),
                ("omitDraft", "true"),
            ]);
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("cursor", cursor);
            }
            let answer = http
                .get(
                    url.as_str(),
                    &login.access_token,
                    &[
                        ("ChatGPT-Account-ID", &login.account_id),
                        ("x-openai-product-sku", "codex"),
                    ],
                    PAGE_BYTES,
                )
                .await
                .ok()?;
            let UsageHttpBody::Read(bytes) = answer.body else {
                return None;
            };
            if !(200..300).contains(&answer.status) || bytes.len() > PAGE_BYTES {
                return None;
            }
            let page: Page = serde_json::from_slice(&bytes).ok()?;
            for entry in page.data {
                let name = entry.name.trim();
                // A pending edit or a failed publish can still have a runnable revision.
                if entry.version_revision.is_some_and(|revision| revision > 1)
                    && entry
                        .latest_ready_version_id
                        .is_some_and(|id| !id.is_empty())
                    && matches!(entry.status.as_str(), "ready" | "pending" | "failed")
                    && super::valid_environment(&entry.id)
                    && !name.is_empty()
                    && name.len() <= 256
                    && !name.chars().any(char::is_control)
                    && seen.insert(entry.id.clone())
                {
                    items.push(
                        json!({"id": entry.id, "name": name, "shared": scope == "workspace"}),
                    );
                }
            }
            let Some(next) = page.next_cursor else { break };
            if next.len() > 4096 || cursors.len() >= 9 || !cursors.insert(next.clone()) {
                return None;
            }
            cursor = Some(next);
        }
    }
    Some(items)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::usage_check::claude::{Unreachable, UsageHttpAnswer};

    struct Pages(bool);
    impl UsageHttp for Pages {
        async fn get<'a>(
            &'a self,
            url: &'a str,
            bearer: &'a str,
            headers: &'a [(&'a str, &'a str)],
            max_bytes: usize,
        ) -> Result<UsageHttpAnswer, Unreachable> {
            assert_eq!(max_bytes, PAGE_BYTES);
            assert_eq!(bearer, "fixture");
            assert_eq!(
                headers,
                [
                    ("ChatGPT-Account-ID", "selected"),
                    ("x-openai-product-sku", "codex")
                ]
            );
            let query = url.strip_prefix(ENDPOINT).unwrap();
            let ready = json!({"id":"local~asenvcfg_one","name":" Project ","status":"pending","latestReadyVersionId":"v1","versionRevision":2,"script":"ignored"});
            let mut other = ready.clone();
            let page = match query {
                "?scope=user&limit=100&omitDraft=true" => {
                    other["id"] = json!("asenvcfg_draft");
                    other["versionRevision"] = json!(1);
                    json!({"data":[ready,other],"nextCursor":"a&b"})
                }
                "?scope=user&limit=100&omitDraft=true&cursor=a%26b" => {
                    other["id"] = json!("asenvcfg_unpublished");
                    other["latestReadyVersionId"] = Value::Null;
                    json!({"data":[other],"nextCursor": self.0.then_some("a&b")})
                }
                "?scope=workspace&limit=100&omitDraft=true" => {
                    other["id"] = json!("org~asenvcfg_two");
                    let mut invalid = other.clone();
                    invalid["id"] = json!("https://example.invalid");
                    json!({"data":[ready,invalid,other]})
                }
                _ => panic!("unexpected catalog request"),
            };
            Ok(UsageHttpAnswer {
                status: 200,
                body: UsageHttpBody::Read(page.to_string().into_bytes()),
            })
        }
    }

    #[tokio::test]
    async fn cloud_catalog_is_scoped_paged_published_and_deduplicated() {
        let login = Tokens {
            account_id: "selected".into(),
            access_token: "fixture".into(),
        };
        assert_eq!(
            published(&Pages(false), &login).await.unwrap(),
            [
                json!({"id":"local~asenvcfg_one","name":"Project","shared":false}),
                json!({"id":"org~asenvcfg_two","name":"Project","shared":true})
            ]
        );
        assert!(published(&Pages(true), &login).await.is_none());
        let directory = tempfile::tempdir().unwrap();
        assert!(list(directory.path()).await.is_none());
    }
}
