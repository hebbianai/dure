use dure_app::{SessionCheckoutAdmissionV1, SessionCheckoutBindingV1, SessionCheckoutIdentityV1};
use hmux_client::{
    ManagedCreateAdvanceResolution, ManagedCreateReconcileRequest, ManagedCreateRequest,
    managed_replacement_root_request,
    recovery_journal::{
        managed_create_ledger::{
            abandoned_chain_is_closed, close_finalized_create, closed_retired_chain,
            resolve_create_origin,
        },
        managed_replacement::replay_request,
    },
};

use crate::{
    AbandonedCreation, CheckoutSessionRuntime, SessionCheckoutError,
    cleanup::finish_retired_checkout,
    create::covers_directory,
    managed_cleanup::{settle_creation, source_is_gone},
    managed_identity,
};

mod legacy;

/// What one Refresh launches.
struct Replacement {
    /// The create the runtime replaces: the refreshed source, or the target of
    /// its last failed Refresh.
    source: ManagedCreateRequest,
    target: ManagedCreateRequest,
    /// Closed targets whose claim is not released yet.
    unreleased: Vec<ManagedCreateReconcileRequest>,
}

fn reconcile_request(request: &ManagedCreateRequest) -> ManagedCreateReconcileRequest {
    ManagedCreateReconcileRequest::new(
        request.idempotency_key(),
        request.session_id(),
        request.workspace_id(),
    )
    .expect("a validated create request has a reconciliation identity")
}

impl CheckoutSessionRuntime {
    /// Choose the target of a Refresh. Every target owns one claim, on the
    /// folder it was first launched in. A failed Refresh closes its target and
    /// releases that claim, and the runtime derives the next target from the
    /// closed one, so each launch claims its own folder first.
    ///
    /// A target left open keeps its claim for the same folder. For another
    /// folder it is closed here, once the ledger proves that nothing of it runs
    /// or can still launch; else it stays and the launch is refused.
    async fn select_replacement(
        &self,
        request: &ManagedCreateRequest,
        agent_owned: bool,
    ) -> Result<Replacement, SessionCheckoutError> {
        let refreshed = reconcile_request(request);
        let mut source = request.clone();
        let mut unreleased = Vec::new();
        loop {
            let target = managed_replacement_root_request(&source)?;
            let failed = reconcile_request(&target);
            let record = self
                .store
                .session_checkout(&managed_identity(
                    &self.namespace,
                    failed.idempotency_key(),
                    failed.session_id(),
                    failed.workspace_id(),
                ))
                .await?;
            let Some(record) = record else {
                return Ok(Replacement {
                    source,
                    target,
                    unreleased,
                });
            };
            let released = record.admission == SessionCheckoutAdmissionV1::Closed;
            // An Agent's own claim covers its launch, so there a target may
            // not hold another one.
            let leaves = record.admission == SessionCheckoutAdmissionV1::Open
                && (agent_owned
                    || covers_directory(&record.binding, request.provider_cwd()).await?
                        != Some(true));
            let root = self.discovery_root.clone();
            let reconciler = self.reconciler.clone();
            let (identity, original) = (failed.clone(), refreshed.clone());
            let passed = tokio::task::spawn_blocking(move || {
                if leaves && !abandoned_chain_is_closed(&root, &identity)? {
                    settle_creation(
                        &root,
                        &identity,
                        &AbandonedCreation::CloseReplacementOf(original.clone()),
                        || Ok(reconciler),
                    )?;
                }
                Ok::<_, SessionCheckoutError>(
                    abandoned_chain_is_closed(&root, &identity)?
                        && source_is_gone(&root, &original)?,
                )
            })
            .await??;
            if !passed {
                return Ok(Replacement {
                    source,
                    target,
                    unreleased,
                });
            }
            if !released {
                unreleased.push(failed);
            }
            source = target;
        }
    }

    /// Called once the new folder is claimed. A claim that cannot be released
    /// now protects its folder longer than needed; removing that checkout
    /// finishes it, so it does not stop this launch.
    async fn release_failed_targets(
        &self,
        source: &ManagedCreateReconcileRequest,
        targets: Vec<ManagedCreateReconcileRequest>,
    ) {
        for target in targets {
            let _ = self
                .reconcile_creation(
                    target,
                    AbandonedCreation::CloseReplacementOf(source.clone()),
                )
                .await;
        }
    }

    /// Same-directory Agent Refresh retains its logical resource owner. An
    /// independent session or changed directory still acquires its own claim.
    pub async fn replace_current_and_advance(
        &self,
        source_request: ManagedCreateRequest,
    ) -> Result<ManagedCreateAdvanceResolution, SessionCheckoutError> {
        self.replace_current_and_advance_observed(source_request, |_| {})
            .await
    }

    /// Request-scoped diagnostics only. The execution task retains the observer
    /// along with its admission ownership if its caller disconnects.
    pub async fn replace_current_and_advance_observed<F>(
        &self,
        source_request: ManagedCreateRequest,
        mut observe: F,
    ) -> Result<ManagedCreateAdvanceResolution, SessionCheckoutError>
    where
        F: FnMut(&'static str) + Send + 'static,
    {
        let runtime = self.clone();
        tokio::spawn(async move {
            observe("checkout.replacement.entry");
            let root = runtime.discovery_root.clone();
            let source_request = tokio::task::spawn_blocking(move || {
                replay_request(&root, &source_request)
                    .map(|saved| saved.unwrap_or(source_request))
                    .map_err(SessionCheckoutError::Journal)
            })
            .await??;
            observe("checkout.replay.ready");
            let source = reconcile_request(&source_request);
            let (origin, binding) = runtime.refresh_checkout_source(&source).await?;
            observe("checkout.source.ready");
            let binding = match binding {
                Some(binding) => Some(binding),
                None => {
                    runtime
                        .adopt_legacy_refresh_checkout(&source_request, &origin)
                        .await?
                }
            };
            let binding = binding.filter(|binding| {
                std::path::Path::new(&binding.working_directory) == source_request.provider_cwd()
            });
            let Replacement {
                source: replaced,
                target,
                unreleased,
            } = runtime
                .select_replacement(&source_request, binding.is_some())
                .await?;
            if let Some(binding) = binding {
                // Older registrations have no committed claim acknowledgement.
                // Confirm their source once, before admitting any new root.
                // The claim may re-register a replaced checkout, so continue
                // with the binding it recorded.
                let binding = if runtime
                    .store
                    .agent_checkout_for_root(&origin)
                    .await?
                    .is_none()
                {
                    let admission = runtime
                        .store
                        .admit_agent_checkout(&binding, &origin)
                        .await?;
                    crate::create::claim_admission(admission, source_request.provider_cwd()).await?
                } else {
                    binding
                };
                observe("checkout.registration.ready");
                let target_identity = managed_identity(
                    &runtime.namespace,
                    target.idempotency_key(),
                    target.session_id(),
                    target.workspace_id(),
                );
                let admission = runtime
                    .store
                    .admit_agent_checkout_replacement(&binding, &origin, &target_identity)
                    .await?;
                observe("checkout.admission.ready");
                runtime.reserve_creation(target, true).await?;
                observe("checkout.reservation.ready");
                crate::create::claim_admission(admission, source_request.provider_cwd()).await?;
                runtime.release_failed_targets(&source, unreleased).await;
                observe("checkout.claim.ready");
                let creator = runtime.creator.clone();
                // No SQL transaction spans runtime launch/stop. Every target is
                // already recorded under the Agent's close fence before launch.
                observe("checkout.broker.start");
                let resolution = tokio::task::spawn_blocking(move || {
                    creator.replace_current_and_advance(replaced)
                })
                .await?
                .map_err(SessionCheckoutError::from)?;
                observe("checkout.broker.ready");
                if matches!(
                    resolution,
                    ManagedCreateAdvanceResolution::Current(_)
                        | ManagedCreateAdvanceResolution::Advanced(_)
                ) && runtime
                    .store
                    .session_checkout(&origin)
                    .await?
                    .is_some_and(|record| record.admission != SessionCheckoutAdmissionV1::Closed)
                {
                    // Mixed-version sources may still own an independent
                    // claim. Release it only after exact runtime retirement;
                    // ordinary retained roots need no retirement scan or Git
                    // cleanup. The Agent's own lifetime remains untouched.
                    runtime.release_replaced_source(source).await?;
                }
                observe("checkout.replacement.ready");
                return Ok(resolution);
            }
            observe("checkout.independent.start");
            let resolution = {
                let launching = runtime.clone();
                let refreshed = source.clone();
                runtime
                    .execute_retained(
                        target,
                        None,
                        true,
                        AbandonedCreation::CloseReplacementOf(source.clone()),
                        move |_| async move {
                            launching
                                .release_failed_targets(&refreshed, unreleased)
                                .await;
                            let creator = launching.creator.clone();
                            Ok::<_, SessionCheckoutError>(
                                tokio::task::spawn_blocking(move || {
                                    creator.replace_current_and_advance(replaced)
                                })
                                .await??,
                            )
                        },
                    )
                    .await?
            };
            observe("checkout.independent.ready");
            if matches!(
                resolution,
                ManagedCreateAdvanceResolution::Current(_)
                    | ManagedCreateAdvanceResolution::Advanced(_)
            ) {
                runtime.release_replaced_source(source).await?;
            }
            observe("checkout.replacement.ready");
            Ok(resolution)
        })
        .await?
    }

    pub(super) async fn refresh_checkout_source(
        &self,
        source: &ManagedCreateReconcileRequest,
    ) -> Result<(SessionCheckoutIdentityV1, Option<SessionCheckoutBindingV1>), SessionCheckoutError>
    {
        let exact = managed_identity(
            &self.namespace,
            source.idempotency_key(),
            source.session_id(),
            source.workspace_id(),
        );
        // Retained logical roots already name their resource owner. Runtime
        // admission and retirement remain the broker's responsibility; only
        // unindexed descendants and legacy roots need ancestry for this lookup.
        if let Some(binding) = self.store.agent_checkout_for_root(&exact).await? {
            return Ok((exact, Some(binding)));
        }
        let discovery = self.discovery_root.clone();
        let origin = source.clone();
        let origin =
            tokio::task::spawn_blocking(move || resolve_create_origin(&discovery, &origin))
                .await??;
        let origin = managed_identity(
            &self.namespace,
            origin.idempotency_key(),
            origin.session_id(),
            origin.workspace_id(),
        );
        let binding = self.registered_agent_checkout(&origin).await?;
        Ok((origin, binding))
    }

    async fn release_replaced_source(
        &self,
        source: ManagedCreateReconcileRequest,
    ) -> Result<(), SessionCheckoutError> {
        let root = self.discovery_root.clone();
        let closed = tokio::task::spawn_blocking(move || {
            // The runtime closes the finished source it was asked to replace,
            // which after a failed Refresh is that Refresh's target.
            close_finalized_create(&root, &source)?;
            closed_retired_chain(&root, &source)
        })
        .await??;
        if let Some(chain) = closed {
            for source in chain.identities() {
                finish_retired_checkout(
                    &self.store,
                    managed_identity(
                        &self.namespace,
                        source.idempotency_key(),
                        source.session_id(),
                        source.workspace_id(),
                    ),
                )
                .await?;
            }
        }
        Ok(())
    }
}
