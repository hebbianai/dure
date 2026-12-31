//! A public OAuth client for one person-supplied MCP resource. Only the
//! credential item retains the discovered endpoints and tokens.
use super::{
    bounded_until, now, post_form, Authorized, Browser, Duration, Error, Instant, Secret, Url,
};
use dure_app::app_sign_in::relay::{ActionV1 as Action, AnswerV1 as Answer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use transport::{endpoint, host_label, pinned_until, resolve};
use zeroize::Zeroizing;

mod discovery;
mod tools;
pub(in crate::mail) use tools::{fingerprint, Observe};
mod transport;
pub(in crate::mail) use transport::parse_custom_address;

pub(in crate::mail) enum ConnectOutcome {
    Connected(Authorized, String),
    ConfirmSignInHost(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    resource: String,
    client_id: String,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
    access_token: Secret,
    refresh_token: Option<Secret>,
    expires_at: Option<u64>,
}

impl Saved {
    fn load(bytes: &[u8]) -> Result<Self, Error> {
        serde_json::from_slice(bytes).map_err(|_| Error::Reconnect)
    }

    fn authorized(&self) -> Result<Authorized, Error> {
        Ok(Authorized {
            email: self.resource.clone(),
            token: Zeroizing::new(serde_json::to_vec(self).map_err(|_| Error::SignIn)?),
        })
    }

    fn revoke_until(&self, deadline: Instant) -> Result<bool, Error> {
        let Some(raw) = &self.revocation_endpoint else {
            return Ok(false);
        };
        let url = endpoint(raw)?;
        let mut revoked = false;
        // Revoking a refresh grant need not invalidate its access token.
        for (token, hint) in self
            .refresh_token
            .iter()
            .map(|r| (r, "refresh_token"))
            .chain([(&self.access_token, "access_token")])
        {
            let reply = post_form(
                &pinned_until(&url, deadline)?,
                url.as_str(),
                &[
                    ("client_id", &self.client_id),
                    ("token", &token.0),
                    ("token_type_hint", hint),
                ],
            )?
            .send()
            .map_err(|_| {
                if Instant::now() >= deadline {
                    Error::Timeout
                } else {
                    Error::Unavailable
                }
            })?;
            let status = reply.status().as_u16();
            let body = if (200..300).contains(&status) {
                Zeroizing::new(Vec::new())
            } else {
                bounded_until(reply, 8192, deadline).map_err(|error| match error {
                    Error::Timeout => Error::Timeout,
                    _ => Error::Unavailable,
                })?
            };
            revoked |= revoke_outcome(status, &body, hint)?;
        }
        Ok(revoked)
    }

    fn revoke(&self) -> Result<bool, Error> {
        self.revoke_until(Instant::now() + Duration::from_secs(8))
    }
}

fn revoke_outcome(status: u16, body: &[u8], hint: &str) -> Result<bool, Error> {
    if (200..300).contains(&status) {
        return Ok(true);
    }
    if matches!(status, 400 | 401) {
        if let Ok(value) = serde_json::from_slice::<Value>(body) {
            return match value["error"].as_str() {
                Some("invalid_token" | "invalid_client" | "invalid_grant") => Ok(true),
                Some("unsupported_token_type") if status == 400 && hint == "access_token" => {
                    Ok(false)
                }
                _ if status == 401 => Ok(false),
                _ => Err(Error::Unavailable),
            };
        }
        if status == 401 {
            return Ok(false);
        }
    }
    Err(Error::Unavailable)
}

#[derive(Deserialize)]
struct Tokens {
    token_type: String,
    access_token: Secret,
    refresh_token: Option<Secret>,
    expires_in: Option<u64>,
    resource: Option<Value>,
}

fn exchange(
    url: &Url,
    client: &str,
    resource: &str,
    grant: &[(&str, &str)],
    deadline: Instant,
) -> Result<Tokens, Error> {
    let mut fields = vec![("client_id", client), ("resource", resource)];
    fields.extend_from_slice(grant);
    let reply = post_form(&pinned_until(url, deadline)?, url.as_str(), &fields)?
        .send()
        .map_err(|_| {
            if Instant::now() >= deadline {
                Error::Timeout
            } else {
                Error::Unavailable
            }
        })?;
    let status = reply.status();
    let body = bounded_until(reply, 32768, deadline)?;
    if !status.is_success() {
        if status == 401
            || (status == 400
                && serde_json::from_slice::<Value>(&body).is_ok_and(|v| {
                    matches!(
                        v["error"].as_str(),
                        Some("invalid_grant" | "invalid_client" | "invalid_token")
                    )
                }))
        {
            return Err(Error::Reconnect);
        }
        return Err(Error::Unavailable);
    }
    parse_tokens(&body, resource)
}

fn parse_tokens(body: &[u8], resource: &str) -> Result<Tokens, Error> {
    let tokens: Tokens = serde_json::from_slice(body).map_err(|_| Error::SignIn)?;
    if !tokens.token_type.eq_ignore_ascii_case("bearer")
        || tokens.access_token.0.trim().is_empty()
        || tokens.access_token.0.contains(char::is_control)
        || tokens.expires_in == Some(0)
        || tokens
            .refresh_token
            .as_ref()
            .is_some_and(|t| t.0.trim().is_empty() || t.0.contains(char::is_control))
        || tokens
            .resource
            .as_ref()
            .is_some_and(|r| r != resource && r != &serde_json::json!([resource]))
    {
        return Err(Error::SignIn);
    }
    Ok(tokens)
}

fn sign_in_host_confirmation(
    pasted_host: &str,
    browser: &Url,
    confirmed_sign_in_host: Option<&str>,
) -> Result<Option<String>, Error> {
    let sign_in_host = host_label(browser)?;
    if sign_in_host != pasted_host && confirmed_sign_in_host != Some(sign_in_host.as_str()) {
        return Ok(Some(sign_in_host));
    }
    Ok(None)
}

pub(in crate::mail) fn connect(
    app: &tauri::AppHandle,
    resource: Url,
    host: String,
    confirmed_sign_in_host: Option<&str>,
) -> Result<ConnectOutcome, Error> {
    let server = discovery::discover(&resource)?;
    if let Some(sign_in_host) =
        sign_in_host_confirmation(&host, &server.browser, confirmed_sign_in_host)?
    {
        return Ok(ConnectOutcome::ConfirmSignInHost(sign_in_host));
    }
    let flow = Browser::open()?;
    let client = discovery::register(&server.registration, &flow.redirect)?;
    let url = flow.url(
        server.browser.as_str(),
        &client,
        &[("resource", resource.as_str())],
    )?;
    resolve(&url)?;
    let code = flow.authorize(app, url, Some((&server.issuer, server.require_issuer)))?;
    drop(flow.server);
    let issued = now()?;
    let tokens = exchange(
        &server.token,
        &client,
        resource.as_str(),
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &flow.verifier),
            ("redirect_uri", &flow.redirect),
        ],
        Instant::now() + Duration::from_secs(20),
    )?;
    let saved = Saved {
        resource: resource.to_string(),
        client_id: client,
        token_endpoint: server.token.to_string(),
        revocation_endpoint: server.revocation.map(|url| url.to_string()),
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: tokens
            .expires_in
            .map(|seconds| issued.saturating_add(seconds)),
    };
    let probe = tools::session(
        &saved,
        tools::Operation::Probe,
        &|_, _| Ok(()),
        Instant::now() + Duration::from_secs(20),
        || Ok(()),
    )
    .and_then(|(answer, name)| {
        let name = probe_name(answer, name, host)?;
        Ok(ConnectOutcome::Connected(saved.authorized()?, name))
    });
    probe.inspect_err(|_| {
        let _ = saved.revoke();
    })
}

fn probe_name(answer: Answer, name: Option<String>, host: String) -> Result<String, Error> {
    match answer {
        Answer::Tools(tools) if !tools.is_empty() => Ok(name.unwrap_or(host)),
        Answer::Tools(_) => Err(Error::NoTools),
        _ => Err(Error::Unavailable),
    }
}

pub(in crate::mail) fn refresh(
    bytes: &[u8],
    force: bool,
    deadline: Instant,
) -> Result<Option<Authorized>, Error> {
    let mut saved = Saved::load(bytes)?;
    let issued = now()?;
    if !force
        && saved.expires_at.is_none_or(|expires| {
            expires > issued + 60 || (saved.refresh_token.is_none() && expires > issued)
        })
    {
        return Ok(None);
    }
    let previous = saved.refresh_token.as_ref().ok_or(Error::Reconnect)?;
    let tokens = exchange(
        &endpoint(&saved.token_endpoint)?,
        &saved.client_id,
        &saved.resource,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", &previous.0),
        ],
        deadline,
    )?;
    saved.access_token = tokens.access_token;
    saved.refresh_token = tokens.refresh_token.or(saved.refresh_token);
    saved.expires_at = tokens
        .expires_in
        .map(|seconds| issued.saturating_add(seconds));
    saved.authorized().map(Some)
}

pub(in crate::mail) fn read(
    bytes: &[u8],
    action: &Action,
    observe: Observe<'_>,
    deadline: Instant,
    current: impl Fn() -> Result<(), Error>,
) -> Result<Answer, Error> {
    let saved = Saved::load(bytes)?;
    tools::session(
        &saved,
        tools::Operation::Read(action),
        observe,
        deadline,
        current,
    )
    .map(|(answer, _)| answer)
}

pub(in crate::mail) fn inspect(
    bytes: &[u8],
    name: &str,
    marks: &mut Option<Value>,
    observe: Observe<'_>,
    deadline: Instant,
) -> Result<Answer, Error> {
    let saved = Saved::load(bytes)?;
    tools::session(
        &saved,
        tools::Operation::Inspect(name, marks),
        observe,
        deadline,
        || Ok(()),
    )
    .map(|(answer, _)| answer)
}

pub(in crate::mail) fn write(
    bytes: &[u8],
    tool: &dure_app::app_sign_in::relay::CustomToolV1,
    marks: &Value,
    arguments: &Value,
    observe: Observe<'_>,
    deadline: Instant,
    current: impl Fn() -> bool,
) -> Result<Answer, Error> {
    let saved = Saved::load(bytes)?;
    // A delayed approval uses only the sign-in that produced its card.
    let check_sign_in = || {
        let at = now()?;
        if saved.expires_at.is_some_and(|end| at >= end) {
            // Distinct from a 401 returned by tools/call after handoff.
            return Err(Error::SignIn);
        }
        Ok(())
    };
    check_sign_in()?;
    tools::session(
        &saved,
        tools::Operation::Approved(tool, marks, arguments),
        observe,
        deadline,
        || {
            if !current() {
                return Err(Error::Unavailable);
            }
            check_sign_in()
        },
    )
    .map(|(answer, _)| answer)
}

pub(in crate::mail) fn revoke_until(bytes: &[u8], deadline: Instant) -> Result<bool, Error> {
    match Saved::load(bytes) {
        Ok(saved) => saved.revoke_until(deadline),
        Err(Error::Reconnect) => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests;
