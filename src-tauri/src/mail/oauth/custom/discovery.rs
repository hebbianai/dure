use super::super::{bounded_until, session, Duration, Error, Instant, Url};
use super::transport::{endpoint, pinned, pinned_until, resolve};
use serde_json::{json, Value};

pub(super) struct Server {
    pub issuer: String,
    pub require_issuer: bool,
    pub browser: Url,
    pub registration: Url,
    pub token: Url,
    pub revocation: Option<Url>,
}

fn challenge(header: &str) -> Option<Url> {
    let prefix = header.get(..7)?;
    if !prefix.eq_ignore_ascii_case("Bearer ") {
        return None;
    }
    header[7..].split(',').find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("resource_metadata") {
            return None;
        }
        let value = value.trim();
        endpoint(
            value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value),
        )
        .ok()
    })
}

fn metadata(url: Url) -> Result<Value, Error> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let reply = pinned_until(&url, deadline)?
        .get(url)
        .header("Accept", "application/json")
        .send()
        .map_err(|_| {
            if Instant::now() >= deadline {
                Error::Timeout
            } else {
                Error::Unavailable
            }
        })?;
    if !reply.status().is_success() {
        return Err(Error::Unavailable);
    }
    serde_json::from_slice(&bounded_until(reply, 65536, deadline)?).map_err(|_| Error::Unavailable)
}

fn well_known(base: &Url, name: &str, path: &str) -> Url {
    let mut url = base.clone();
    url.set_query(None);
    url.set_path(&format!("/.well-known/{name}{path}"));
    url
}

fn resource_metadata(resource: &Url) -> Result<Value, Error> {
    let probe = session::initialize(pinned(resource)?.post(resource.clone())).send();
    let hinted = probe.ok().filter(|r| r.status() == 401).and_then(|reply| {
        reply
            .headers()
            .get_all(reqwest::header::WWW_AUTHENTICATE)
            .iter()
            .find_map(|value| challenge(value.to_str().ok()?))
    });
    let name = "oauth-protected-resource";
    let specific = (resource.path() != "/").then(|| well_known(resource, name, resource.path()));
    for url in hinted
        .into_iter()
        .chain(specific)
        .chain([well_known(resource, name, "")])
    {
        if let Ok(document) = metadata(url) {
            // The pasted resource, never the challenge host, receives the token.
            if document["resource"]
                .as_str()
                .and_then(|raw| endpoint(raw).ok())
                .as_ref()
                == Some(resource)
            {
                return Ok(document);
            }
        }
    }
    Err(Error::SignIn)
}

fn server_metadata(issuer: &Url) -> Result<Value, Error> {
    let path = issuer.path().trim_end_matches('/');
    let mut oidc = issuer.clone();
    oidc.set_path(&format!("{path}/.well-known/openid-configuration"));
    let mut candidates = vec![well_known(issuer, "oauth-authorization-server", path)];
    if !path.is_empty() {
        candidates.push(well_known(issuer, "openid-configuration", path));
    }
    candidates.push(oidc);
    candidates
        .into_iter()
        .find_map(|url| metadata(url).ok())
        .ok_or(Error::SignIn)
}

fn server(document: &Value, issuer: &str) -> Result<Server, Error> {
    if document["issuer"] != issuer {
        return Err(Error::SignIn);
    }
    let registration = document["registration_endpoint"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::NoSelfRegistration)?;
    if !document["code_challenge_methods_supported"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|m| m == "S256"))
    {
        return Err(Error::SignIn);
    }
    let field = |name: &str| endpoint(document[name].as_str().ok_or(Error::SignIn)?);
    let browser = field("authorization_endpoint")?;
    if browser.query_pairs().any(|(name, _)| {
        matches!(
            name.as_ref(),
            "client_id"
                | "redirect_uri"
                | "response_type"
                | "state"
                | "code_challenge"
                | "code_challenge_method"
                | "resource"
                | "scope"
        )
    }) {
        return Err(Error::SignIn);
    }
    Ok(Server {
        issuer: issuer.to_owned(),
        require_issuer: document["authorization_response_iss_parameter_supported"] == true,
        browser,
        token: field("token_endpoint")?,
        registration: endpoint(registration)?,
        revocation: document
            .get("revocation_endpoint")
            .filter(|value| !value.is_null())
            .map(|_| field("revocation_endpoint"))
            .transpose()?,
    })
}

pub(super) fn discover(resource: &Url) -> Result<Server, Error> {
    let protected = resource_metadata(resource)?;
    let issuer = protected["authorization_servers"][0]
        .as_str()
        .ok_or(Error::SignIn)?;
    let base = endpoint(issuer)?;
    if base.query().is_some() {
        return Err(Error::SignIn);
    }
    let server = server(&server_metadata(&base)?, issuer)?;
    for url in [&server.browser, &server.token]
        .into_iter()
        .chain(server.revocation.as_ref())
    {
        resolve(url)?;
    }
    Ok(server)
}

pub(super) fn registration(status: u16, body: &[u8], redirect: &str) -> Result<String, Error> {
    if matches!(status, 401 | 403 | 404 | 405) {
        return Err(Error::NoSelfRegistration);
    }
    let value = serde_json::from_slice::<Value>(body).map_err(|_| Error::Unavailable)?;
    if !(200..300).contains(&status) || value.get("error").is_some() {
        return Err(match value["error"].as_str() {
            Some(
                "invalid_client_metadata"
                | "invalid_redirect_uri"
                | "invalid_software_statement"
                | "unapproved_software_statement"
                | "unsupported_registration"
                | "unsupported_client_registration"
                | "registration_disabled"
                | "registration_not_allowed"
                | "registration_not_supported"
                | "access_denied"
                | "unauthorized_client"
                | "invalid_client"
                | "unsupported_grant_type"
                | "unsupported_token_endpoint_auth_method",
            ) => Error::NoSelfRegistration,
            _ => Error::Unavailable,
        });
    }
    if value
        .get("client_secret")
        .is_some_and(|secret| !secret.is_null() && secret.as_str() != Some(""))
        || value
            .get("token_endpoint_auth_method")
            .is_some_and(|method| method != "none")
    {
        return Err(Error::NoSelfRegistration);
    }
    if value
        .get("redirect_uris")
        .is_some_and(|uris| uris != &json!([redirect]))
    {
        return Err(Error::SignIn);
    }
    value["client_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty() && id.len() <= 512 && !id.contains(char::is_control))
        .map(str::to_owned)
        .ok_or(Error::SignIn)
}

pub(super) fn register(url: &Url, redirect: &str) -> Result<String, Error> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let reply = pinned_until(url, deadline)?
        .post(url.clone())
        .json(&json!({
            "client_name":"Dure","redirect_uris":[redirect],
            "grant_types":["authorization_code","refresh_token"],
            "response_types":["code"],"token_endpoint_auth_method":"none"
        }))
        .send()
        .map_err(|_| {
            if Instant::now() >= deadline {
                Error::Timeout
            } else {
                Error::Unavailable
            }
        })?;
    let status = reply.status().as_u16();
    if matches!(status, 401 | 403 | 404 | 405) {
        return Err(Error::NoSelfRegistration);
    }
    registration(status, &bounded_until(reply, 16384, deadline)?, redirect)
}

#[test]
fn discovery_uses_the_issuer_and_requires_public_client_registration_and_pkce() {
    let issuer = "https://id.example/tenant";
    let base = endpoint(issuer).unwrap();
    assert_eq!(
        well_known(&base, "oauth-authorization-server", base.path()).as_str(),
        "https://id.example/.well-known/oauth-authorization-server/tenant"
    );
    assert_eq!(
        challenge(r#"Bearer realm="docs", resource_metadata="https://docs.example/meta""#)
            .unwrap()
            .as_str(),
        "https://docs.example/meta"
    );
    assert!(challenge(r#"Bearer resource_metadata="https://localhost/""#).is_none());
    let mut doc = json!({"issuer":issuer,"authorization_endpoint":"https://id.example/auth","token_endpoint":"https://id.example/token"});
    assert!(matches!(
        server(&doc, issuer),
        Err(Error::NoSelfRegistration)
    ));
    doc["registration_endpoint"] = json!("https://id.example/register");
    assert!(server(&doc, issuer).is_err());
    doc["code_challenge_methods_supported"] = json!(["plain"]);
    assert!(server(&doc, issuer).is_err());
    doc["code_challenge_methods_supported"] = json!(["S256"]);
    doc["revocation_endpoint"] = Value::Null;
    assert!(server(&doc, issuer).unwrap().revocation.is_none());
    assert!(server(&doc, "https://other.example").is_err());
    doc["token_endpoint"] = json!("http://id.example/token");
    assert!(server(&doc, issuer).is_err());
}
