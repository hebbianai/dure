//! Physical creation admission owned by the existing checkout-use authority.

use super::*;
use std::process::Output;

#[cfg(unix)]
#[path = "creation/lease_unix.rs"]
mod lease;
#[cfg(windows)]
#[path = "creation/lease_windows.rs"]
mod lease;

pub use lease::ExecutionAnchor;
use lease::ExecutionLease;

impl ExecutionLease {
    /// Reacquire for cleanup so any Git children that inherited this lease
    /// finish first. A newer creation may win it in the meantime.
    fn release_after_retirement(self, authority: &Authority) {
        drop(self);
        retire_execution_lease(authority);
    }

    fn apply(
        &self,
        request: PreparedRequest,
        loaded: Option<LoadedState>,
    ) -> Result<GitCheckoutUseReceiptV1, GitCheckoutUseError> {
        self.anchor()?;
        apply_loaded_request_using(request, loaded, |authority, expected, state| {
            compare_and_swap_using(authority, expected, state, |args| {
                self.run_git(&authority.repository, args)
                    .map_err(|cause| instance_error(cause, InstanceErrorContext::Git))
            })
        })
    }
}

fn execution_error(error: std::io::Error) -> GitCheckoutUseError {
    GitCheckoutUseError::new(
        "checkout_use_git_failed",
        format!("checkout execution lease: {error}"),
    )
}

fn reconciliation_required(message: &str) -> GitCheckoutUseError {
    GitCheckoutUseError::new("checkout_use_creation_reconcile_required", message)
}

/// The directory identity is part of a started creation's recovery token.
fn lease_directory(authority: &Authority) -> std::path::PathBuf {
    authority
        .git_common_dir
        .join("dure-checkout-execution-v1")
        .join(&authority.path_digest)
}

/// Cleanup is best effort after the durable removal. A successor can already
/// be using the same path, so check the current phase under its execution lock.
pub(super) fn retire_execution_lease(authority: &Authority) {
    let path = lease_directory(authority);
    if dunce::canonicalize(&path).is_ok_and(|canonical| canonical == dunce::simplified(&path)) {
        ExecutionLease::retire(authority);
        let _ = fs::remove_dir(path.parent().expect("lease directory has a parent"));
    }
}

fn still_removed(authority: &Authority) -> bool {
    matches!(read_state(authority), Ok(Some(current)) if current.state.phase() == Phase::Removed)
}

// Recursive mkdir can report AlreadyExists when a directory disappeared
// between its failed mkdir and the check that the entry is a directory.
fn lease_path_changed(path: &Path, error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    error.kind() == ErrorKind::NotFound
        || (error.kind() == ErrorKind::AlreadyExists
            && (path.is_dir()
                || matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)))
}

/// Only `admit` mints this prefix, and only while holding the execution lease
/// that lasts as long as its Git children, so a free lease proves such a start
/// has ended.
const BOUND_CREATION_START_PREFIX: &str = "checkout-create-start-";

/// Holds one still-admitted creation and its actual Git execution lifetime.
/// Dropping this object closes the parent's descriptor; it never explicitly
/// unlocks a description still inherited by an original Git process.
pub struct AdmittedGitCheckoutCreation {
    request: PreparedRequest,
    lease: ExecutionLease,
    reservation: GitCheckoutCreationReservationV1,
    activation_id: OperationIdV1,
    start_request: PreparedRequest,
}

/// Retains execution ownership during read-only preflight, without publishing
/// a reservation. Only `admit` grants physical creation authority.
pub struct GitCheckoutCreationOperation {
    request: PreparedRequest,
    lease: ExecutionLease,
    binding: String,
}

/// Returns `None` for resolution only, never permission to recreate a checkout.
/// This performs bounded blocking Git/lock I/O; async adapters run admission
/// off their event loop and keep the returned owner through physical execution.
pub fn prepare_git_checkout_creation(
    repository: &Path,
    target: &Path,
    registration_id: &OperationIdV1,
    frozen_inputs: &[&str],
) -> Result<Option<GitCheckoutCreationOperation>, GitCheckoutUseError> {
    let request = prepare_request(&GitCheckoutUseRequestV1 {
        schema_version: GIT_CHECKOUT_USE_SCHEMA_VERSION_V1,
        repository_path: path_string(repository, "creation repository")
            .map_err(|error| instance_error(error, InstanceErrorContext::Request))?,
        operation_id: registration_id.clone(),
        action: GitCheckoutUseActionV1::ReserveCreation {
            checkout_path: path_string(target, "creation target")
                .map_err(|error| instance_error(error, InstanceErrorContext::Request))?,
            owner_id: registration_id.clone(),
        },
    })?;
    let lease = ExecutionLease::acquire(&request.authority)?;
    let mut loaded = read_state(&request.authority)?;
    // A preserved checkout removed out of band leaves an active generation
    // whose claims are all released. Nothing owns that path any more, so
    // retire the generation as already absent and admit a fresh creation.
    if loaded.as_ref().is_some_and(|loaded| {
        loaded.state.phase() == Phase::Active
            && !loaded.state.claims.values().any(Claim::is_active)
            && matches!(
                fs::symlink_metadata(&request.authority.canonical_path),
                Err(ref cause) if cause.kind() == std::io::ErrorKind::NotFound
            )
    }) {
        let revision = loaded.as_ref().map_or(0, |loaded| loaded.state.revision);
        let retirement = request.retire_absent(
            OperationIdV1::new(format!(
                "{}-retire-absent-r{revision}",
                registration_id.as_str()
            ))
            .map_err(|_| state_error("derived absent retirement operation id is invalid"))?,
        )?;
        // A concurrent creator may retire first, the old owner may claim
        // again, or the path may reappear; the fresh state below decides.
        match apply_loaded_request(retirement, loaded) {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.code,
                    "checkout_use_phase_conflict"
                        | "checkout_use_in_use"
                        | "checkout_use_creation_reconcile_required"
                ) => {}
            Err(error) => return Err(error),
        }
        loaded = read_state(&request.authority)?;
    }
    if let Some(loaded) = &loaded {
        match loaded.state.phase() {
            Phase::Active | Phase::Removing => return Ok(None),
            Phase::Removed if loaded.state.claims.contains_key(registration_id.as_str()) => {
                lease.release_after_retirement(&request.authority);
                return Err(phase_conflict(
                    "a retired creation cannot create another checkout",
                ));
            }
            _ => {}
        }
    }
    if loaded
        .as_ref()
        .is_none_or(|loaded| loaded.state.phase() == Phase::Removed)
        && fs::symlink_metadata(&request.authority.canonical_path).is_ok()
    {
        return Ok(None);
    }
    let (device, inode) = lease.directory_id()?;
    let mut fields = vec![
        registration_id.as_str(),
        &request.authority.path_digest,
        &device,
        &inode,
    ];
    fields.extend_from_slice(frozen_inputs);
    let binding = digest_fields(
        &request.authority.repository,
        b"dure-checkout-creation-execution-v1",
        &fields,
    )?;
    Ok(Some(GitCheckoutCreationOperation {
        request,
        lease,
        binding,
    }))
}

impl GitCheckoutCreationOperation {
    /// Reject preflight without minting a reservation. An interrupted earlier
    /// attempt may already own one; retire only that same operation if absent.
    /// Returns whether that retirement discarded an interrupted checkout.
    pub fn abort(self) -> Result<bool, GitCheckoutUseError> {
        let Some(loaded) = read_state(&self.request.authority)? else {
            return Ok(false);
        };
        let reservation = match &loaded.state.lifecycle {
            Lifecycle::Creating(
                CreatingState::Reserved(reservation) | CreatingState::Started { reservation, .. },
            ) => reservation,
            _ => return Ok(false),
        };
        if !self
            .request
            .matches_operation(&reservation.operation_id, &reservation.request_digest)
        {
            return Ok(false);
        }
        if loaded.state.creation_start().is_some() {
            return self.admit()?.abort_if_absent();
        }
        let abort_id = OperationIdV1::new(format!("checkout-create-reject-{}", self.binding))
            .map_err(|_| state_error("derived creation rejection identity is invalid"))?;
        let request = self.request.creation_abort(abort_id, &reservation.token)?;
        self.lease.apply(request, Some(loaded))?;
        self.lease.release_after_retirement(&self.request.authority);
        Ok(false)
    }

    /// The other operation whose reservation blocks this creation, if the
    /// held execution lease can vouch that none of its Git work remains.
    pub fn retirable_owner(&self) -> Result<Option<OperationIdV1>, GitCheckoutUseError> {
        let loaded = read_state(&self.request.authority)?;
        loaded
            .as_ref()
            .and_then(|loaded| retirable_reservation(&self.request, &loaded.state))
            .map(|(reservation, _)| {
                OperationIdV1::new(reservation.operation_id.clone())
                    .map_err(|_| state_error("stored creation reservation identity is invalid"))
            })
            .transpose()
    }

    /// Retire `owner`'s reservation so this creation can be admitted. A free
    /// lease only proves no Git work remains; the caller must separately know
    /// that `owner` has ended, because a reservation made outside `admit`
    /// holds no lease at all. Returns false, changing nothing, when the
    /// reservation moved on or its target is materialized or registered.
    pub fn retire_finished_owner(
        &self,
        owner: &OperationIdV1,
    ) -> Result<bool, GitCheckoutUseError> {
        let loaded = read_state(&self.request.authority)?;
        let Some((state, reservation, start)) = loaded.as_ref().and_then(|loaded| {
            retirable_reservation(&self.request, &loaded.state)
                .filter(|(reservation, _)| reservation.operation_id == owner.as_str())
                .map(|(reservation, start)| (&loaded.state, reservation, start))
        }) else {
            return Ok(false);
        };
        let quiescent_start = start
            .map(|start| {
                OperationIdV1::new(start.operation_id.clone())
                    .map(|id| (id, start.request_digest.clone()))
                    .map_err(|_| state_error("stored creation start identity is invalid"))
            })
            .transpose()?;
        let abort_id = OperationIdV1::new(format!(
            "checkout-create-retire-{}-r{}",
            self.binding, state.revision
        ))
        .map_err(|_| state_error("derived creation retirement identity is invalid"))?;
        let retirement =
            self.request
                .creation_abort_of(abort_id, &reservation.token, quiescent_start)?;
        match self.lease.apply(retirement, loaded) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.code,
                    "checkout_use_phase_conflict"
                        | "checkout_use_operation_conflict"
                        | "checkout_use_creation_reconcile_required"
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub fn admit(self) -> Result<AdmittedGitCheckoutCreation, GitCheckoutUseError> {
        let Self {
            request,
            lease,
            binding,
        } = self;
        let loaded = read_state(&request.authority)?;
        let previous_start = loaded
            .as_ref()
            .and_then(|loaded| match &loaded.state.lifecycle {
                Lifecycle::Creating(CreatingState::Started { start, .. }) => Some(start),
                _ => None,
            })
            .cloned();
        let receipt = lease.apply(request.clone(), loaded)?;
        let GitCheckoutUseOutcomeV1::CreationReserved { reservation } = receipt.outcome else {
            return Err(state_error(
                "creation admission did not return its reservation",
            ));
        };
        let start_id = OperationIdV1::new(format!("{BOUND_CREATION_START_PREFIX}{binding}"))
            .map_err(|_| state_error("derived creation start identity is invalid"))?;
        let activation_id = OperationIdV1::new(format!("checkout-create-activate-{binding}"))
            .map_err(|_| state_error("derived creation activation identity is invalid"))?;
        let start_request = request.creation_start(start_id, &reservation.reservation_token)?;
        if let Some(start) = previous_start {
            if !start_request.matches_operation(&start.operation_id, &start.request_digest) {
                return Err(reconciliation_required(
                    "started creation belongs to different inputs or an unbound execution lifetime",
                ));
            }
        } else {
            let loaded = read_state(&request.authority)?;
            lease.apply(start_request.clone(), loaded)?;
        }
        Ok(AdmittedGitCheckoutCreation {
            request,
            lease,
            reservation,
            activation_id,
            start_request,
        })
    }
}

/// The reservation another operation left behind, with its start. A start not
/// minted under the execution lease says nothing about whether it has ended.
fn retirable_reservation<'a>(
    request: &PreparedRequest,
    state: &'a State,
) -> Option<(&'a Slot, Option<&'a Slot>)> {
    let Lifecycle::Creating(creating) = &state.lifecycle else {
        return None;
    };
    let (reservation, start) = match creating {
        CreatingState::Reserved(reservation) => (reservation, None),
        CreatingState::Started { reservation, start } => (reservation, Some(start)),
    };
    (!request.is_operation(&reservation.operation_id)
        && start.is_none_or(|start| start.operation_id.starts_with(BOUND_CREATION_START_PREFIX)))
    .then_some((reservation, start))
}

impl AdmittedGitCheckoutCreation {
    /// What a Git command that writes this checkout is started with.
    pub fn execution_anchor(&self) -> Result<ExecutionAnchor<'_>, GitCheckoutUseError> {
        self.lease.anchor()
    }

    /// Retire a failed creator only after its original inheriting writers end.
    /// The reducer still refuses any materialized or registered checkout. The
    /// only thing removed here is a checkout Git still marks as initializing,
    /// which a killed `worktree add` leaves behind and nothing else can have
    /// used; no ownership ref or other checkout directory is touched. Returns
    /// whether such a checkout was discarded.
    pub fn abort_if_absent(mut self) -> Result<bool, GitCheckoutUseError> {
        self.lease = self.lease.quiesce()?;
        let discarded = self.discard_interrupted_checkout()?;
        let abort_id = OperationIdV1::new(format!(
            "checkout-create-abort-{}",
            self.start_request.operation_digest()
        ))
        .map_err(|_| state_error("derived creation abort identity is invalid"))?;
        let request = self
            .start_request
            .creation_abort(abort_id, &self.reservation.reservation_token)?;
        let loaded = read_state(&request.authority)?;
        self.lease.apply(request, loaded)?;
        self.lease.release_after_retirement(&self.request.authority);
        Ok(discarded)
    }

    fn discard_interrupted_checkout(&self) -> Result<bool, GitCheckoutUseError> {
        let authority = &self.request.authority;
        let interrupted = super::super::worktree_initialization_interrupted(
            &authority.repository,
            Path::new(&authority.canonical_path),
        )
        .map_err(|cause| instance_error(cause, InstanceErrorContext::Git))?;
        if !interrupted {
            return Ok(false);
        }
        self.lease.anchor()?;
        // Git refuses a locked worktree unless the force is doubled.
        let output = self
            .lease
            .run_git(
                &authority.repository,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    "--force",
                    &authority.canonical_path,
                ],
            )
            .map_err(|cause| instance_error(cause, InstanceErrorContext::Git))?;
        if !output.status.success() {
            return Err(reconciliation_required(&format!(
                "interrupted checkout could not be removed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(true)
    }

    /// Commit the original reservation's claim only after the physical writer
    /// has finished and its exact checkout instance can be captured.
    pub fn activate(mut self) -> Result<(), GitCheckoutUseError> {
        self.lease = self.lease.quiesce()?;
        let instance = super::super::capture_git_checkout_instance_at(
            &self.request.authority.repository,
            Path::new(&self.request.authority.canonical_path),
        )
        .map_err(|error| instance_error(error, InstanceErrorContext::ExactIdentity))?;
        let request = prepare_request(&GitCheckoutUseRequestV1 {
            schema_version: GIT_CHECKOUT_USE_SCHEMA_VERSION_V1,
            repository_path: path_string(&self.request.authority.repository, "creation repository")
                .map_err(|error| instance_error(error, InstanceErrorContext::Request))?,
            operation_id: self.activation_id,
            action: GitCheckoutUseActionV1::ActivateCreation {
                instance,
                reservation_token: self.reservation.reservation_token,
            },
        })?;
        let loaded = read_state(&request.authority)?;
        self.lease.apply(request, loaded)?;
        Ok(())
    }
}
