include!("../../../src/team/host.rs");

impl TeamHost {
    /// The same host, offering its teams only `features`.
    pub(super) fn offering(mut self, features: &'static [&'static str]) -> Self {
        self.features = features;
        self
    }

    /// The same host, taking test keys or not whatever this process was
    /// started with.
    pub(super) fn with_test_keys(mut self, test_keys: bool) -> Self {
        self.test_keys = test_keys;
        self
    }

    /// What seals this hosting's watch cursors.
    pub(super) fn cursors(&self) -> &CursorKey {
        &self.cursors
    }

    /// The newest entry of `organization`'s membership log, as a member's
    /// app holds it when it signs.
    pub(super) async fn head(
        &self,
        organization: &OrgId,
    ) -> Result<dure_team::identity::LogHead, TeamHostError> {
        let store = self.store(organization).await?;
        look(&store, |facts| facts.head()).await
    }

    /// Carries out one command in `organization` as `who`, unsigned: how
    /// the tests reach the host's command path without a device's key.
    pub(super) async fn run(
        &self,
        organization: &OrgId,
        who: Proven,
        command: Command,
    ) -> Result<Result<Reply, Refusal>, TeamHostError> {
        self.serve(organization, who, move |host, ids, caller| {
            dure_team::host::serve_command(host, ids, caller, &command)
        })
        .await
    }
}
