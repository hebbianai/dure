use dure_app::provider_account_invocation_v1;
use hmux_client::ProviderStateEnvironment;

/// Moves `command`, a process of `provider` with `environment` applied, onto
/// the account `environment` selects, if any: the invocation's arguments,
/// which come first, and its variables. A process on the person's own login
/// is left as it is.
pub(crate) fn apply_account_invocation(
    command: &mut tokio::process::Command,
    provider: &str,
    environment: &ProviderStateEnvironment,
) {
    let Some(invocation) = provider_account_invocation_v1(provider) else {
        return;
    };
    if let Some(account) = invocation.selected_account(environment.values()) {
        command
            .args(invocation.arguments(account))
            .envs(invocation.environment().iter().copied());
    }
}
