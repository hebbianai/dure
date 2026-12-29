//! agy's own record of trusted folders in a disposable home, for the paths
//! where Dure removes a worktree and one where it brings it back.

use std::path::{Path, PathBuf};

use super::*;

pub(super) struct AgyTrust {
    settings: PathBuf,
    before: Value,
}

/// A home where agy trusts `repository` and a folder of the person's.
pub(super) fn agy_trusting(state: &mut ServiceState, home: &Path, repository: &Path) -> AgyTrust {
    let home = dunce::canonicalize(home).unwrap();
    let settings = home.join(".gemini/antigravity-cli/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let before = json!({
        "theme": "dark",
        "trustedWorkspaces": [dunce::canonicalize(repository).unwrap(), home.join("theirs")],
    });
    fs::write(&settings, before.to_string()).unwrap();
    state.credential_profiles = Arc::new(
        provider_credential_profile::ProviderCredentialProfileRegistry::with_platform_home(
            home.join("trust-dure-home"),
            Some(home),
            Arc::clone(&state.store),
        ),
    );
    AgyTrust { settings, before }
}

pub(super) fn agy() -> (ProviderIdV1, AgentExecutionProfileV1) {
    (
        ProviderIdV1::new("antigravity").unwrap(),
        AgentExecutionProfileV1::ProviderDefault,
    )
}

impl AgyTrust {
    pub(super) async fn carry(&self, state: &ServiceState, worktree: &Path) {
        let (provider, profile) = agy();
        let carried = state
            .credential_profiles
            .carry_repository_trust(&provider, &profile, worktree);
        assert_eq!(carried.await, Ok(true));
        self.assert_trusts(worktree);
    }

    pub(super) fn assert_trusts(&self, worktree: &Path) {
        let mut expected = self.before.clone();
        expected["trustedWorkspaces"]
            .as_array_mut()
            .unwrap()
            .push(json!(dunce::canonicalize(worktree).unwrap()));
        assert_eq!(self.now(), expected);
    }

    pub(super) fn assert_as_before(&self) {
        assert_eq!(self.now(), self.before);
    }

    fn now(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.settings).unwrap()).unwrap()
    }
}
