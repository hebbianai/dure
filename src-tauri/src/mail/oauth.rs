//! Personal desktop mail sign-in. Run off the UI thread. The picker, browser
//! callback and token exchange stay native. Only the system store gets the
//! serialized credential, and no endpoint comes from the file or an agent.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::Url;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::{Duration, Instant};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use zeroize::{Zeroize, Zeroizing};

mod reads;
pub(super) use reads::{get_thread, search_threads, Message, Thread};

const AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const MAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.messages.readonly";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Cancelled,
    InvalidClient,
    Timeout,
    SignIn,
    WrongAccount,
    Reconnect,
    TooLong,
    Unavailable,
}

pub(super) struct Authorized {
    pub email: String,
    pub token: Zeroizing<Vec<u8>>,
}

#[derive(Deserialize, Serialize)]
struct Desktop {
    client_id: String,
    client_secret: Secret,
}

#[derive(Deserialize, Serialize)]
#[serde(transparent)]
struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Deserialize, Serialize)]
struct Saved {
    client: Desktop,
    account: Identity,
    refresh_token: Secret,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: Secret,
    refresh_token: Option<Secret>,
    scope: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Identity {
    sub: String,
    email: String,
    email_verified: bool,
}

fn desktop(bytes: &[u8]) -> Result<Desktop, Error> {
    #[derive(Deserialize)]
    struct Download {
        installed: Desktop,
    }
    let client = serde_json::from_slice::<Download>(bytes)
        .map_err(|_| Error::InvalidClient)?
        .installed;
    let name = client
        .client_id
        .strip_suffix(".apps.googleusercontent.com")
        .unwrap_or("");
    if name.is_empty()
        || name.len() > 256
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || client.client_secret.0.trim().is_empty()
        || client.client_secret.0.len() > 512
    {
        return Err(Error::InvalidClient);
    }
    Ok(client)
}

pub(super) fn connect(app: &tauri::AppHandle) -> Result<Authorized, Error> {
    let path = app
        .dialog()
        .file()
        .add_filter("JSON", &["json"])
        .blocking_pick_file()
        .ok_or(Error::Cancelled)?
        .into_path()
        .map_err(|_| Error::InvalidClient)?;
    let metadata = path.symlink_metadata().map_err(|_| Error::InvalidClient)?;
    if !metadata.is_file() || metadata.len() > 16384 {
        return Err(Error::InvalidClient);
    }
    let file = std::fs::File::open(path).map_err(|_| Error::InvalidClient)?;
    let bytes = bounded(file, 16384).map_err(|_| Error::InvalidClient)?;
    sign_in(app, desktop(&bytes)?, None)
}

pub(super) fn reconnect(app: &tauri::AppHandle, saved: &[u8]) -> Result<Authorized, Error> {
    let saved: Saved = serde_json::from_slice(saved).map_err(|_| Error::InvalidClient)?;
    sign_in(app, saved.client, Some(&saved.account))
}

/// The provider revokes the whole grant, including other clients of the same
/// cloud project. Only call on an explicit disconnect, never on a token change.
pub(super) fn revoke(saved: &[u8]) -> Result<(), Error> {
    Service::open()?.revoke(saved)
}

fn sign_in(
    app: &tauri::AppHandle,
    client: Desktop,
    previous: Option<&Identity>,
) -> Result<Authorized, Error> {
    let server = tiny_http::Server::http("127.0.0.1:0").map_err(|_| Error::Unavailable)?;
    let redirect = format!("http://{}/", server.server_addr());
    let state = random_string()?;
    let verifier = Zeroizing::new(random_string()?);
    let url = authorization_url(&client, &redirect, &state, &verifier)?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|_| Error::Unavailable)?;
    let code = receive_code(&server, &state)?;
    drop(server);
    Service::open()?.authorize(client, previous, &redirect, &verifier, &code)
}

fn random_string() -> Result<String, Error> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut_slice()).map_err(|_| Error::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

fn authorization_url(
    client: &Desktop,
    redirect: &str,
    state: &str,
    verifier: &str,
) -> Result<Url, Error> {
    Url::parse_with_params(
        AUTHORIZE,
        [
            ("client_id", client.client_id.as_str()),
            ("redirect_uri", redirect),
            ("state", state),
            ("response_type", "code"),
            ("access_type", "offline"),
            ("prompt", "select_account consent"),
            ("scope", &format!("openid email {MAIL_SCOPE}")),
            ("code_challenge_method", "S256"),
            (
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            ),
        ],
    )
    .map_err(|_| Error::SignIn)
}

fn receive_code(server: &tiny_http::Server, state: &str) -> Result<Zeroizing<String>, Error> {
    let end = Instant::now() + Duration::from_secs(300);
    let host = server.server_addr().to_string();
    while Instant::now() < end {
        let request = server
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .map_err(|_| Error::Unavailable)?
            .ok_or(Error::Timeout)?;
        let valid = request.method() == &tiny_http::Method::Get
            && request
                .headers()
                .iter()
                .any(|h| h.field.equiv("Host") && h.value.as_str() == host);
        let reply = valid.then(|| callback(request.url(), state)).flatten();
        if let Some(code) = reply {
            let _ = request.respond(
                tiny_http::Response::from_string("Return to Dure to finish signing in.")
                    .with_header(
                        tiny_http::Header::from_bytes("Cache-Control", "no-store").unwrap(),
                    )
                    .with_header(
                        tiny_http::Header::from_bytes("Referrer-Policy", "no-referrer").unwrap(),
                    ),
            );
            return code;
        }
        let _ = request.respond(tiny_http::Response::empty(400));
    }
    Err(Error::Timeout)
}

// Ignore unrelated browser requests. A matching denial ends only this attempt.
fn callback(path: &str, state: &str) -> Option<Result<Zeroizing<String>, Error>> {
    if !path.starts_with("/?") || path.len() > 8192 {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let mut matched = false;
    let mut code = None;
    let mut denied = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" if !matched && value == state => matched = true,
            "code" if code.is_none() && !value.is_empty() => {
                code = Some(Zeroizing::new(value.into_owned()))
            }
            "error" if !denied => denied = true,
            "code" | "state" | "error" => return None,
            _ => {}
        }
    }
    matched.then(|| {
        if denied {
            Err(Error::Cancelled)
        } else {
            code.ok_or(Error::SignIn)
        }
    })
}

fn bounded(body: impl Read, limit: u64) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut bytes = Zeroizing::new(Vec::new());
    body.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    if bytes.len() as u64 > limit {
        return Err(Error::TooLong);
    }
    Ok(bytes)
}

fn response<T: DeserializeOwned>(request: RequestBuilder, limit: u64) -> Result<T, Error> {
    json_response(request.send().map_err(|_| Error::Unavailable)?, limit)
}

fn json_response<T: DeserializeOwned>(reply: Response, limit: u64) -> Result<T, Error> {
    let status = reply.status();
    let bytes = bounded(reply, limit).map_err(|_| Error::Unavailable)?;
    if !status.is_success() {
        if status == 401
            || (status == 400
                && serde_json::from_slice::<serde_json::Value>(&bytes)
                    .is_ok_and(|value| value["error"] == "invalid_grant"))
        {
            return Err(Error::Reconnect);
        }
        return Err(Error::Unavailable);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)
}

struct Service<'a> {
    http: Client,
    token: &'a str,
    user: &'a str,
    mail: &'a str,
    revocation: &'a str,
}

impl Service<'_> {
    fn open() -> Result<Self, Error> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Ok(Self {
            http: Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|_| Error::Unavailable)?,
            token: "https://oauth2.googleapis.com/token",
            revocation: "https://oauth2.googleapis.com/revoke",
            user: "https://openidconnect.googleapis.com/v1/userinfo",
            mail: "https://gmailmcp.googleapis.com/mcp/v1",
        })
    }

    fn revoke(&self, bytes: &[u8]) -> Result<(), Error> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|_| Error::Reconnect)?;
        let reply = self
            .post_form(self.revocation, &[("token", &saved.refresh_token.0)])?
            .send()
            .map_err(|_| Error::Unavailable)?;
        // A retry can arrive after a successful revoke and a failed local write.
        if reply.status() == 200
            || (reply.status() == 400
                && serde_json::from_slice::<serde_json::Value>(
                    &bounded(reply, 8192).map_err(|_| Error::Unavailable)?,
                )
                .is_ok_and(|v| v["error"] == "invalid_token"))
        {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }

    // Use URL's form encoder, then POST the encoded fields in the body only.
    fn post_form(&self, endpoint: &str, fields: &[(&str, &str)]) -> Result<RequestBuilder, Error> {
        let form = Url::parse_with_params(endpoint, fields).map_err(|_| Error::Unavailable)?;
        Ok(self
            .http
            .post(endpoint)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form.query().ok_or(Error::SignIn)?.to_owned()))
    }

    fn authorize(
        &self,
        client: Desktop,
        previous: Option<&Identity>,
        redirect: &str,
        verifier: &str,
        code: &str,
    ) -> Result<Authorized, Error> {
        let (tokens, identity) = self.exchange(
            &client,
            previous,
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", verifier),
                ("redirect_uri", redirect),
            ],
        )?;
        let refresh_token = tokens
            .refresh_token
            .filter(|s| !s.0.is_empty())
            .ok_or(Error::SignIn)?;
        self.check_mail(&tokens.access_token.0)?;
        let saved = Saved {
            client,
            account: identity,
            refresh_token,
        };
        Ok(Authorized {
            email: saved.account.email.clone(),
            token: Zeroizing::new(serde_json::to_vec(&saved).map_err(|_| Error::SignIn)?),
        })
    }

    fn exchange(
        &self,
        client: &Desktop,
        previous: Option<&Identity>,
        grant: &[(&str, &str)],
    ) -> Result<(Tokens, Identity), Error> {
        let mut fields = vec![
            ("client_id", client.client_id.as_str()),
            ("client_secret", client.client_secret.0.as_str()),
        ];
        fields.extend_from_slice(grant);
        let tokens: Tokens = response(self.post_form(self.token, &fields)?, 32768)?;
        let mut mail = false;
        for scope in tokens.scope.split_ascii_whitespace() {
            match scope {
                MAIL_SCOPE => mail = true,
                "openid" | "email" | "https://www.googleapis.com/auth/userinfo.email" => {}
                _ => return Err(Error::SignIn),
            }
        }
        if !mail || tokens.access_token.0.is_empty() {
            return Err(Error::SignIn);
        }
        let user: Identity = response(
            self.http.get(self.user).bearer_auth(&tokens.access_token.0),
            16384,
        )?;
        if !user.email_verified
            || user.sub.is_empty()
            || !user.email.contains('@')
            || user.email.contains(char::is_whitespace)
        {
            return Err(Error::SignIn);
        }
        if previous.is_some_and(|old| old != &user) {
            return Err(Error::WrongAccount);
        }
        Ok((tokens, user))
    }
}

#[cfg(test)]
mod tests;
