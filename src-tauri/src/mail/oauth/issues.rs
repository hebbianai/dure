//! The tracker is a public desktop client. Only a fresh browser flow can
//! change accounts. A refresh is tied to the saved resource and client.
use super::{
    bounded_with_deadline, json_response_until, now, post_form, private_client,
    private_client_until, remaining, response, Authorized, Browser, Error, Instant, Secret,
};
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

mod reads;
pub(in crate::mail) use reads::read_issues;

pub(in crate::mail) const ISSUES_HOST: &str = "mcp.linear.app";
const READ: &str = "read";

struct Tracker {
    http: Client,
    deadline: Option<Instant>,
    issuer: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    resource: String,
    client_id: String,
    workspace: String,
    access_token: Secret,
    refresh_token: Secret,
    expires_at: u64,
}

impl Saved {
    fn authorized(self) -> Result<Authorized, Error> {
        Ok(Authorized {
            token: Zeroizing::new(serde_json::to_vec(&self).map_err(|_| Error::SignIn)?),
            email: self.workspace,
        })
    }
}

pub(in crate::mail) fn connect_issues(app: &tauri::AppHandle) -> Result<Authorized, Error> {
    let api = Tracker::open()?;
    let flow = Browser::open()?;
    let client = api.register(&flow.redirect)?;
    let url = api.authorization_url(&flow, &client)?;
    let code = flow.authorize(app, url, Some((&api.issuer, true)))?;
    drop(flow.server);
    api.authorize(client, &flow.redirect, &flow.verifier, &code)
}

pub(in crate::mail) fn refresh_issues(
    bytes: &[u8],
    force: bool,
    deadline: Instant,
) -> Result<Option<Authorized>, Error> {
    let api = Tracker::open_until(deadline)?;
    api.refresh(api.load(bytes)?, force)
}

// False means local removal can finish but the person needs to check
// the grant at the service, just as for a missing credential.
pub(in crate::mail) fn revoke_issues(bytes: &[u8]) -> Result<bool, Error> {
    let api = Tracker::open()?;
    match api.load(bytes) {
        Ok(saved) => api.revoke(&saved).map(|()| true),
        // A corrupt record cannot identify a grant. It must still be removable.
        Err(Error::Reconnect) => Ok(false),
        Err(error) => Err(error),
    }
}

impl Tracker {
    fn open() -> Result<Self, Error> {
        Ok(Self {
            http: private_client()?,
            deadline: None,
            issuer: format!("https://{ISSUES_HOST}"),
        })
    }

    fn open_until(deadline: Instant) -> Result<Self, Error> {
        Ok(Self {
            http: private_client_until(deadline)?,
            deadline: Some(deadline),
            issuer: format!("https://{ISSUES_HOST}"),
        })
    }

    fn resource(&self) -> String {
        format!("{}/mcp/readonly", self.issuer)
    }

    fn load(&self, bytes: &[u8]) -> Result<Saved, Error> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|_| Error::Reconnect)?;
        if saved.resource != self.resource() || saved.workspace.is_empty() {
            return Err(Error::Reconnect);
        }
        Ok(saved)
    }

    fn register(&self, redirect: &str) -> Result<String, Error> {
        #[derive(Deserialize)]
        struct ClientInfo {
            client_id: String,
            token_endpoint_auth_method: String,
            redirect_uris: Vec<String>,
        }
        let info: ClientInfo = response(
            self.http
                .post(format!("{}/register", self.issuer))
                .json(&json!({
                    "client_name":"Dure", "redirect_uris":[redirect],
                    "grant_types":["authorization_code","refresh_token"],
                    "token_endpoint_auth_method":"none", "scope":READ
                })),
            16384,
        )?;
        if info.client_id.trim().is_empty()
            || info.client_id.contains(char::is_control)
            || info.client_id.len() > 512
            || info.token_endpoint_auth_method != "none"
            || info.redirect_uris != [redirect]
        {
            return Err(Error::SignIn);
        }
        Ok(info.client_id)
    }

    fn authorization_url(&self, flow: &Browser, client: &str) -> Result<reqwest::Url, Error> {
        flow.url(
            &format!("{}/authorize", self.issuer),
            client,
            &[("scope", READ), ("resource", &self.resource())],
        )
    }

    fn authorize(
        &self,
        client: String,
        redirect: &str,
        verifier: &str,
        code: &str,
    ) -> Result<Authorized, Error> {
        let mut grant = self.exchange(
            &client,
            &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", verifier),
                ("redirect_uri", redirect),
            ],
            None,
        )?;
        grant.workspace = self.workspace(&grant.access_token.0).inspect_err(|_| {
            let _ = self.revoke(&grant);
        })?;
        grant.authorized()
    }

    fn refresh(&self, saved: Saved, force: bool) -> Result<Option<Authorized>, Error> {
        if !force && saved.expires_at > now()? + 60 {
            return Ok(None);
        }
        let mut grant = self.exchange(
            &saved.client_id,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &saved.refresh_token.0),
                ("scope", READ),
            ],
            Some(&saved.refresh_token),
        )?;
        grant.workspace = saved.workspace;
        grant.authorized().map(Some)
    }

    fn exchange(
        &self,
        client: &str,
        grant: &[(&str, &str)],
        previous: Option<&Secret>,
    ) -> Result<Saved, Error> {
        // OAuth allows omission only when the granted scope is unchanged.
        #[derive(Deserialize)]
        struct Tokens {
            access_token: Secret,
            refresh_token: Option<Secret>,
            token_type: String,
            expires_in: u64,
            #[serde(default = "requested")]
            scope: String,
            resource: Option<Value>,
        }
        fn requested() -> String {
            READ.to_owned()
        }
        let resource = self.resource();
        let mut fields = vec![("client_id", client), ("resource", resource.as_str())];
        fields.extend_from_slice(grant);
        let tokens: Tokens =
            json_response_until(self.token_request(&fields)?, 32768, self.deadline)?;
        let refresh_token = tokens
            .refresh_token
            .or_else(|| previous.map(|token| Secret(token.0.clone())))
            .filter(|token| !token.0.trim().is_empty());
        if tokens.scope != READ
            || !tokens.token_type.eq_ignore_ascii_case("bearer")
            || tokens
                .resource
                .is_some_and(|r| r != resource && r != json!([resource]))
            || tokens.access_token.0.trim().is_empty()
            || refresh_token.is_none()
            || tokens.expires_in == 0
        {
            // Even a refused sign-in can leave an active grant upstream.
            if let Some(refresh) = refresh_token {
                let _ = self.revoke_token(client, &refresh, "refresh_token");
            } else if !tokens.access_token.0.trim().is_empty() {
                let _ = self.revoke_token(client, &tokens.access_token, "access_token");
            }
            return Err(if previous.is_some() {
                Error::Reconnect
            } else {
                Error::SignIn
            });
        }
        Ok(Saved {
            resource,
            workspace: String::new(),
            client_id: client.to_owned(),
            access_token: tokens.access_token,
            refresh_token: refresh_token.ok_or(Error::SignIn)?,
            expires_at: now()?.checked_add(tokens.expires_in).ok_or(Error::SignIn)?,
        })
    }

    fn revoke(&self, saved: &Saved) -> Result<(), Error> {
        self.revoke_token(&saved.client_id, &saved.refresh_token, "refresh_token")
    }

    fn revoke_token(&self, client: &str, token: &Secret, hint: &str) -> Result<(), Error> {
        // The advertised revocation endpoint is the token endpoint. The
        // refresh token revokes the grant, including its access tokens.
        match self.token_request(&[
            ("client_id", client),
            ("token", &token.0),
            ("token_type_hint", hint),
        ]) {
            Ok(reply) if reply.status() == 200 => Ok(()),
            Err(Error::Reconnect) => Ok(()),
            _ => Err(Error::Unavailable),
        }
    }

    // A forgotten grant ends renewal but completes revocation. Network
    // errors and inconclusive replies leave the credential available to retry.
    fn token_request(&self, fields: &[(&str, &str)]) -> Result<Response, Error> {
        let mut request = post_form(&self.http, &format!("{}/token", self.issuer), fields)?;
        if let Some(deadline) = self.deadline {
            request = request.timeout(remaining(deadline)?);
        }
        let reply = request.send().map_err(|_| {
            if self.deadline.is_some_and(|end| Instant::now() >= end) {
                Error::Timeout
            } else {
                Error::Unavailable
            }
        })?;
        if matches!(reply.status().as_u16(), 400 | 401) {
            let body =
                bounded_with_deadline(reply, 8192, self.deadline).map_err(|error| match error {
                    Error::Timeout => Error::Timeout,
                    _ => Error::Unavailable,
                })?;
            let error: Value = serde_json::from_slice(&body).map_err(|_| Error::Unavailable)?;
            return Err(match error["error"].as_str() {
                Some("invalid_client" | "invalid_grant" | "invalid_token") => Error::Reconnect,
                _ => Error::Unavailable,
            });
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
