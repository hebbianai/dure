use serde::Deserialize;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SshTargetRequest {
    pub(crate) host_id: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) auth: String,
    pub(crate) secret_id: Option<String>,
    pub(crate) key_path: Option<String>,
    pub(crate) host_key_fingerprints: Vec<String>,
    pub(crate) ssh_config_alias: Option<String>,
    pub(crate) known_hosts_name: Option<String>,
    #[serde(default)]
    pub(crate) route_digest: Option<String>,
}

impl SshTargetRequest {
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_host_id(&self.host_id)?;
        if self.host.trim().is_empty() || self.user.trim().is_empty() || self.port == 0 {
            return Err("remote_hmux_target_invalid: host, port, and user are required".into());
        }
        validate_fingerprints(&self.host_key_fingerprints)?;
        Ok(())
    }

    /// The account a connection to this target reached: the user it logs in
    /// as, and `accepted_key`, the one pinned key its host was accepted with.
    /// A phone tells that account's rows from another machine's by it
    /// (#2247). Only that key: the pins may file other machines' keys under
    /// the same name. An SSH config alias logs in as no other user: a route
    /// whose `User` differs from the saved one is refused before any login
    /// (`Destination::require_saved`). Only `remote_hmux` reports it, which the
    /// Windows build leaves out.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn account(&self, accepted_key: String) -> dure_hub_protocol::offer::HostMachine {
        dure_hub_protocol::offer::HostMachine {
            user: self.user.clone(),
            host_key_fingerprints: vec![accepted_key],
        }
    }

    pub(crate) fn checkout_options(&self) -> Result<super::SshOptions, String> {
        self.validate()?;
        Ok(self.ssh_options())
    }

    /// [`Self::checkout_options`] for what a phone asks for there.
    #[cfg(unix)]
    pub(crate) fn phone_options(&self) -> Result<super::SshOptions, String> {
        Ok(super::SshOptions {
            for_phone: true,
            ..self.checkout_options()?
        })
    }

    pub(crate) fn ssh_options(&self) -> super::SshOptions {
        super::SshOptions {
            host: self.host.clone(),
            port: Some(self.port),
            user: self.user.clone(),
            auth: Some(self.auth.clone()),
            secret_id: self.secret_id.clone(),
            password: None,
            key_path: self.key_path.clone(),
            for_phone: false,
            host_key_fingerprints: self.host_key_fingerprints.clone(),
            ssh_config_alias: self.ssh_config_alias.clone(),
            known_hosts_name: self.known_hosts_name.clone(),
            route_digest: self.route_digest.clone(),
        }
    }
}

fn validate_host_id(host_id: &str) -> Result<(), String> {
    if host_id.is_empty()
        || host_id.len() > 256
        || !host_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'))
    {
        return Err("remote_hmux_host_id_invalid: registered host id is invalid".into());
    }
    Ok(())
}

fn validate_fingerprints(fingerprints: &[String]) -> Result<(), String> {
    if fingerprints.is_empty()
        || fingerprints.iter().any(|fingerprint| {
            let Some(value) = fingerprint.strip_prefix("SHA256:") else {
                return true;
            };
            value.len() < 16
                || value.len() > 128
                || !value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'_' | b'-' | b'=')
                })
        })
    {
        return Err(
            "remote_hmux_host_untrusted: at least one valid pinned SHA256 host key is required"
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> SshTargetRequest {
        serde_json::from_value(serde_json::json!({
            "hostId": "saved-host", "host": "example.test", "port": 22,
            "user": "developer", "auth": "auto",
            "hostKeyFingerprints": ["SHA256:abcdefghijklmnop"]
        }))
        .unwrap()
    }

    #[test]
    fn checkout_preparation_leaves_authentication_to_the_actual_ssh_connection() {
        let mut target = target();
        // Preparation carries references, even when keys or secrets are not
        // available yet. The connection owns agent/default-key authentication.
        target.key_path = Some("/not/a/local/key".into());
        target.secret_id = Some("credential-reference".into());
        let options = target.checkout_options().unwrap();
        assert_eq!(options.auth.as_deref(), Some("auto"));
        assert_eq!(options.key_path, target.key_path);
        assert_eq!(options.secret_id, target.secret_id);
        assert_eq!(options.host_key_fingerprints, target.host_key_fingerprints);
        assert_eq!(options.ssh_config_alias, None);
        assert!(options.password.is_none());
        assert!(!options.for_phone);
    }

    #[test]
    fn a_host_from_an_ssh_config_alias_keeps_its_alias_for_the_connection() {
        let mut target = target();
        target.ssh_config_alias = Some("db-via-bastion".into());
        target.known_hosts_name = Some("db-trust".into());
        let options = target.checkout_options().unwrap();
        assert_eq!(options.ssh_config_alias.as_deref(), Some("db-via-bastion"));
        assert_eq!(options.known_hosts_name.as_deref(), Some("db-trust"));
    }

    #[test]
    fn a_missing_pin_cannot_turn_a_saved_target_into_an_unpinned_connection() {
        let mut target = target();
        target.host_key_fingerprints.clear();
        assert!(target.checkout_options().is_err());
    }
}
