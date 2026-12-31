//! Desktop sign-in. Run off the UI thread. The picker, browser
//! callback and token exchange stay native. Only the system store gets the
//! serialized credential, and no endpoint comes from the file or an agent.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::Url;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use zeroize::{Zeroize, Zeroizing};

pub(super) mod custom;
mod issues;
mod reads;
mod session;
pub(super) use issues::{connect_issues, read_issues, refresh_issues, revoke_issues, ISSUES_HOST};
pub(super) use reads::{get_thread, search_threads};

const AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const MAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.messages.readonly";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Error {
    Cancelled,
    InvalidClient,
    InvalidAddress,
    NoSelfRegistration,
    NoTools,
    Forbidden,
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
    let flow = Browser::open()?;
    let url = authorization_url(&flow, &client)?;
    let code = flow.authorize(app, url, None)?;
    drop(flow.server);
    Service::open()?.authorize(client, previous, &flow.redirect, &flow.verifier, &code)
}

fn authorization_url(flow: &Browser, client: &Desktop) -> Result<Url, Error> {
    flow.url(
        AUTHORIZE,
        &client.client_id,
        &[
            ("access_type", "offline"),
            ("prompt", "select_account consent"),
            ("scope", &format!("openid email {MAIL_SCOPE}")),
        ],
    )
}

struct Browser {
    server: tiny_http::Server,
    redirect: String,
    state: String,
    verifier: Zeroizing<String>,
}

impl Browser {
    fn open() -> Result<Self, Error> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|_| Error::Unavailable)?;
        Ok(Self {
            redirect: format!("http://{}/", server.server_addr()),
            server,
            state: random_string()?,
            verifier: Zeroizing::new(random_string()?),
        })
    }

    fn url(&self, endpoint: &str, client: &str, extra: &[(&str, &str)]) -> Result<Url, Error> {
        let mut url = Url::parse_with_params(
            endpoint,
            [
                ("client_id", client),
                ("redirect_uri", &self.redirect),
                ("state", &self.state),
                ("response_type", "code"),
                ("code_challenge_method", "S256"),
                (
                    "code_challenge",
                    &URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes())),
                ),
            ],
        )
        .map_err(|_| Error::SignIn)?;
        url.query_pairs_mut().extend_pairs(extra);
        Ok(url)
    }

    fn authorize(
        &self,
        app: &tauri::AppHandle,
        url: Url,
        issuer: Option<(&str, bool)>,
    ) -> Result<Zeroizing<String>, Error> {
        app.opener()
            .open_url(url.as_str(), None::<&str>)
            .map_err(|_| Error::Unavailable)?;
        receive_code(&self.server, &self.state, issuer)
    }
}

fn now() -> Result<u64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| Error::Unavailable)
}

fn random_string() -> Result<String, Error> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    getrandom::fill(bytes.as_mut_slice()).map_err(|_| Error::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes.as_slice()))
}

fn receive_code(
    server: &tiny_http::Server,
    state: &str,
    issuer: Option<(&str, bool)>,
) -> Result<Zeroizing<String>, Error> {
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
        let reply = valid
            .then(|| callback(request.url(), state, issuer))
            .flatten();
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
fn callback(
    path: &str,
    state: &str,
    issuer: Option<(&str, bool)>,
) -> Option<Result<Zeroizing<String>, Error>> {
    if !path.starts_with("/?") || path.len() > 8192 {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let mut matched = false;
    let mut issuer_matched = false;
    let mut code = None;
    let mut denied = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "iss" if !issuer_matched && issuer.is_some_and(|(expected, _)| value == expected) => {
                issuer_matched = true
            }
            "iss" if issuer.is_some() => return None,
            "state" if !matched && value == state => matched = true,
            "code" if code.is_none() && !value.is_empty() => {
                code = Some(Zeroizing::new(value.into_owned()))
            }
            "error" if !denied => denied = true,
            "code" | "state" | "error" => return None,
            _ => {}
        }
    }
    (matched && (issuer_matched || !matches!(issuer, Some((_, true))))).then(|| {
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

pub(super) fn bounded_until(
    mut body: impl Read,
    limit: u64,
    deadline: Instant,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let mut bytes = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0u8; 8192]);
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        let room = ((limit + 1).saturating_sub(bytes.len() as u64) as usize).min(chunk.len());
        let read = match body.read(&mut chunk[..room]) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error)
                if error.kind() == std::io::ErrorKind::TimedOut || Instant::now() >= deadline =>
            {
                return Err(Error::Timeout);
            }
            Err(_) => return Err(Error::Unavailable),
        };
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() as u64 > limit {
            return Err(Error::TooLong);
        }
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
    }
    Ok(bytes)
}

pub(super) fn bounded_with_deadline(
    body: impl Read,
    limit: u64,
    deadline: Option<Instant>,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    match deadline {
        Some(end) => bounded_until(body, limit, end),
        None => bounded(body, limit),
    }
}

fn response<T: DeserializeOwned>(request: RequestBuilder, limit: u64) -> Result<T, Error> {
    response_until(request, limit, None)
}

fn response_until<T: DeserializeOwned>(
    request: RequestBuilder,
    limit: u64,
    deadline: Option<Instant>,
) -> Result<T, Error> {
    let reply = request.send().map_err(|_| {
        if deadline.is_some_and(|end| Instant::now() >= end) {
            Error::Timeout
        } else {
            Error::Unavailable
        }
    })?;
    json_response_until(reply, limit, deadline)
}

fn json_response_until<T: DeserializeOwned>(
    reply: Response,
    limit: u64,
    deadline: Option<Instant>,
) -> Result<T, Error> {
    let status = reply.status();
    let bytes = bounded_with_deadline(reply, limit, deadline).map_err(|error| match error {
        Error::Timeout => Error::Timeout,
        _ => Error::Unavailable,
    })?;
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

pub(super) fn remaining(deadline: Instant) -> Result<Duration, Error> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(Error::Timeout);
    }
    Ok(left)
}

fn private_client() -> Result<Client, Error> {
    private_builder().build().map_err(|_| Error::Unavailable)
}

pub(super) fn private_client_until(deadline: Instant) -> Result<Client, Error> {
    private_builder_until(deadline)?
        .build()
        .map_err(|_| Error::Unavailable)
}

pub(super) fn private_builder_until(
    deadline: Instant,
) -> Result<reqwest::blocking::ClientBuilder, Error> {
    Ok(private_builder().timeout(remaining(deadline)?))
}

fn private_builder() -> reqwest::blocking::ClientBuilder {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
}

// Use URL's form encoder, then POST the encoded fields in the body only.
fn post_form(
    http: &Client,
    endpoint: &str,
    fields: &[(&str, &str)],
) -> Result<RequestBuilder, Error> {
    let mut form = Url::parse(endpoint).map_err(|_| Error::Unavailable)?;
    form.set_query(None);
    form.query_pairs_mut().extend_pairs(fields);
    Ok(http
        .post(endpoint)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form.query().ok_or(Error::SignIn)?.to_owned()))
}

struct Service<'a> {
    http: Client,
    deadline: Option<Instant>,
    token: &'a str,
    user: &'a str,
    mail: &'a str,
    revocation: &'a str,
}

impl Service<'_> {
    fn open() -> Result<Self, Error> {
        Ok(Self {
            http: private_client()?,
            deadline: None,
            token: "https://oauth2.googleapis.com/token",
            revocation: "https://oauth2.googleapis.com/revoke",
            user: "https://openidconnect.googleapis.com/v1/userinfo",
            mail: "https://gmailmcp.googleapis.com/mcp/v1",
        })
    }

    fn open_until(deadline: Instant) -> Result<Self, Error> {
        Ok(Self {
            http: private_client_until(deadline)?,
            deadline: Some(deadline),
            token: "https://oauth2.googleapis.com/token",
            revocation: "https://oauth2.googleapis.com/revoke",
            user: "https://openidconnect.googleapis.com/v1/userinfo",
            mail: "https://gmailmcp.googleapis.com/mcp/v1",
        })
    }

    fn bounded_request(&self, request: RequestBuilder) -> Result<RequestBuilder, Error> {
        match self.deadline {
            Some(deadline) => Ok(request.timeout(remaining(deadline)?)),
            None => Ok(request),
        }
    }

    fn revoke(&self, bytes: &[u8]) -> Result<(), Error> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|_| Error::Reconnect)?;
        let reply = post_form(
            &self.http,
            self.revocation,
            &[("token", &saved.refresh_token.0)],
        )?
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
        let tokens: Tokens = response_until(
            self.bounded_request(post_form(&self.http, self.token, &fields)?)?,
            32768,
            self.deadline,
        )?;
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
        let user: Identity = response_until(
            self.bounded_request(self.http.get(self.user).bearer_auth(&tokens.access_token.0))?,
            16384,
            self.deadline,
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
