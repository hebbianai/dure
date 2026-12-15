//! Where a hub's phone alerts go (#660).
//!
//! Every build sends them to the official push service, [`OFFICIAL`]. A fork
//! or a community build that runs its own service names it in
//! [`OVERRIDE_FILE`], in the Dure home. The person writes that file and Dure
//! only reads it, again at each use, so a change applies without a restart.
//! A file that is there but cannot be used turns alerts off: falling back to
//! the official service would hand a self-hoster's phone tokens to a service
//! they chose not to use.
//!
//! The file sits in the Dure home, not in the hub's own folder, so it holds
//! whichever process hosts the hub: the app and its backend share the home,
//! and neither the move of the hub to the backend nor Start over, which set
//! the hub's folder aside, can leave it behind.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use url::Url;

/// The official push service, as a base URL. A source constant, like the
/// default relay: the address is no secret, and every build reaches it with
/// no build or environment wiring.
const OFFICIAL: &str = "https://push.dureai.dev/";

/// The file in the Dure home that names another service:
/// `{"hub_push_service_version": 1, "endpoint": "https://…/"}`.
pub const OVERRIDE_FILE: &str = "hub-push-service.json";
const OVERRIDE_VERSION: u16 = 1;
/// Far more than a version and an address take.
const OVERRIDE_MAX_BYTES: u64 = 4096;

const UNUSABLE: &str = "The custom push service file cannot be used, so phone alerts are off";
const NO_SERVICE: &str = "This computer has no configured push service";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    hub_push_service_version: u16,
    endpoint: String,
}

/// A request the push service serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Register,
    Send,
}

/// The API a request is made in: v1 for a phone that never spoke V2, v2 with
/// its grant (#660 S3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Api {
    V1,
    V2,
}

impl Api {
    /// Each request's path under the base URL.
    fn path(self, route: Route) -> &'static str {
        match (self, route) {
            (Self::V1, Route::Register) => "v1/register",
            (Self::V1, Route::Send) => "v1/send",
            (Self::V2, Route::Register) => "v2/register",
            (Self::V2, Route::Send) => "v2/send",
        }
    }
}

/// Where a hub was told its push service is.
#[derive(Clone, Debug)]
pub(super) enum Address {
    /// The official service, unless the Dure home at this path names
    /// another.
    Home(PathBuf),
    /// A base URL as given, or no service: a test's, or the QA recorder's.
    Given(Option<String>),
}

/// The service an address leads to now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Resolved {
    /// HTTPS with no credentials, query or fragment, ending in '/'.
    base: Url,
    official: bool,
}

impl Resolved {
    pub(super) fn url(&self, api: Api, route: Route) -> Url {
        self.base
            .join(api.path(route))
            .expect("a route is a relative path under a base that ends in '/'")
    }

    /// What a signed v2 request names as the service it is for, so it cannot
    /// be replayed to another: the base URL as the service's
    /// `DURE_PUSH_AUDIENCE` lists it, ending in '/'.
    pub(super) fn audience(&self) -> &str {
        self.base.as_str()
    }

    /// Whether it is the official service, which serves `/v2`: a `/v2` it
    /// answers 404 to is never retried over `/v1`.
    pub(super) fn official(&self) -> bool {
        self.official
    }

    /// The service's origin, as Settings names a custom one and a phone
    /// registered over `/v1` instead of `/v2` is tied to it.
    pub(super) fn origin(&self) -> String {
        self.base.origin().ascii_serialization()
    }
}

impl Address {
    /// The service to use now, or why there is none.
    pub(super) fn resolve(&self) -> Result<Resolved, &'static str> {
        match self {
            Self::Home(home) => in_home(home),
            Self::Given(Some(base)) => Ok(Resolved {
                base: base_url(base).ok_or(UNUSABLE)?,
                official: false,
            }),
            Self::Given(None) => Err(NO_SERVICE),
        }
    }

    /// What Settings names. None where no Dure home says anything: a test's
    /// service, or none.
    pub(super) fn in_use(&self) -> Option<ServiceInUse> {
        let resolved = self.resolve();
        Some(match (self, resolved) {
            (_, Ok(service)) if service.official => ServiceInUse::Official,
            (_, Ok(service)) => ServiceInUse::Custom {
                origin: service.origin(),
            },
            (Self::Home(home), Err(_)) => ServiceInUse::Unusable {
                file: home.join(OVERRIDE_FILE),
            },
            (Self::Given(_), Err(_)) => return None,
        })
    }
}

/// Only a plain file this account owns and no other may write, read whole
/// and small: it decides where phone tokens go. A link, also one that leads
/// nowhere, is no missing file.
fn in_home(home: &Path) -> Result<Resolved, &'static str> {
    let file = home.join(OVERRIDE_FILE);
    let bytes = match dure_private_files::read_owned_file(&file, OVERRIDE_MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Resolved {
                base: base_url(OFFICIAL).ok_or(UNUSABLE)?,
                official: true,
            });
        }
        Err(_) => return Err(UNUSABLE),
    };
    let named: Override = serde_json::from_slice(&bytes).map_err(|_| UNUSABLE)?;
    if named.hub_push_service_version != OVERRIDE_VERSION {
        return Err(UNUSABLE);
    }
    // One rule: a file in effect is a custom service, also when it names
    // the official one.
    Ok(Resolved {
        base: base_url(&named.endpoint).ok_or(UNUSABLE)?,
        official: false,
    })
}

/// HTTPS with no credentials, query or fragment, made to end in '/' so that
/// `https://host/push` serves `https://host/push/v1/send`.
fn base_url(endpoint: &str) -> Option<Url> {
    let mut url = Url::parse(endpoint).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Some(url)
}

/// Which push service a hub's alerts go to, as Settings names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServiceInUse {
    Official,
    /// Named in [`OVERRIDE_FILE`]. It receives the alert tokens of every
    /// phone paired with this computer.
    Custom {
        origin: String,
    },
    /// Alerts go nowhere: the override file at `file` cannot be used.
    Unusable {
        file: PathBuf,
    },
}

impl ServiceInUse {
    /// Read a status field that may name none this build knows: a backend
    /// from before #660 said only whether it had a service (`"configured"`
    /// or `"none"`), and a later one may name another kind. Both are None.
    pub fn read_known<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        Ok(Option::<serde_json::Value>::deserialize(deserializer)?
            .and_then(|value| serde_json::from_value(value).ok()))
    }
}

#[cfg(test)]
#[path = "address_tests.rs"]
mod tests;
