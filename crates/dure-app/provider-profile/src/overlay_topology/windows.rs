use std::path::Path;

pub fn check_provider_profile_links(
    _provider: &str,
    _home: &Path,
    _account: &Path,
) -> Result<(), String> {
    Err(crate::platform::multiple_accounts())
}

pub(crate) use check_provider_profile_links as link_provider_profile_shared_state;
