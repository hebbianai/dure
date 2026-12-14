//! Where a hub's phone alerts go (#660).
//!
//! Every build sends them to the official push service, [`OFFICIAL`]. A fork
//! or a community build that runs its own service names it in
//! [`OVERRIDE_FILE`], in the folder that holds the hub's device list. The
//! person writes that file and Dure only reads it, again at each use, so a
//! change applies without a restart. A file that is there but cannot be used
//! turns alerts off: falling back to the official service would hand a
//! self-hoster's phone tokens to a service they chose not to use.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use url::Url;

/// The official push service, as a base URL. A source constant, like the
/// default relay: the address is no secret, and every build reaches it with
/// no build or environment wiring.
const OFFICIAL: &str = "https://push.dureai.dev/";

/// The file, beside the hub's device list, that names another service:
/// `{"hub_push_service_version": 1, "endpoint": "https://…/"}`.
pub const OVERRIDE_FILE: &str = "hub-push-service.json";
const OVERRIDE_VERSION: u16 = 1;

const UNUSABLE: &str = "The custom push service file cannot be used, so phone alerts are off";
const NO_SERVICE: &str = "This computer has no configured push service";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    hub_push_service_version: u16,
    endpoint: String,
}

/// A request the push service serves, under its base URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Register,
    Send,
}

impl Route {
    fn path(self) -> &'static str {
        match self {
            Self::Register => "v1/register",
            Self::Send => "v1/send",
        }
    }
}

/// Where a hub was told its push service is.
#[derive(Clone, Debug)]
pub(super) enum Address {
    /// The official service, unless the hub folder at this path names
    /// another.
    Hub(PathBuf),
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
    pub(super) fn url(&self, route: Route) -> Url {
        self.base
            .join(route.path())
            .expect("a route is a relative path under a base that ends in '/'")
    }
}

impl Address {
    /// The service to use now, or why there is none.
    pub(super) fn resolve(&self) -> Result<Resolved, &'static str> {
        match self {
            Self::Hub(folder) => in_folder(folder),
            Self::Given(Some(base)) => Ok(Resolved {
                base: base_url(base).ok_or(UNUSABLE)?,
                official: false,
            }),
            Self::Given(None) => Err(NO_SERVICE),
        }
    }

    pub(super) fn in_use(&self) -> ServiceInUse {
        match self.resolve() {
            Ok(service) if service.official => ServiceInUse::Official,
            Ok(service) => ServiceInUse::Custom {
                origin: service.base.origin().ascii_serialization(),
            },
            Err(_) => ServiceInUse::Off,
        }
    }
}

fn in_folder(folder: &Path) -> Result<Resolved, &'static str> {
    let bytes = match std::fs::read(folder.join(OVERRIDE_FILE)) {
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
    /// Alerts go nowhere: the override file cannot be used.
    Off,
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
