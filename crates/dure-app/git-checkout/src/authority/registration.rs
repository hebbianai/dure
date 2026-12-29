use super::*;
use crate::GitCheckoutRegistrationV1;

pub(super) fn active_claim<'a>(
    state: &'a State,
    operation_id: &OperationIdV1,
) -> Result<&'a Claim, GitCheckoutUseError> {
    let claim = state
        .claims
        .get(operation_id.as_str())
        .ok_or_else(|| state_error("replayed claim lost its authority-owned row"))?;
    if state.phase() != Phase::Active || !claim.is_active() {
        return Err(phase_conflict(
            "a retired checkout claim is not launch authority",
        ));
    }
    Ok(claim)
}

/// Resolve the checkout containing a working directory without treating a Git
/// command failure as proof that the directory is outside a repository.
fn linked_checkout(
    working_directory: &Path,
) -> Result<Option<(std::path::PathBuf, std::path::PathBuf)>, GitCheckoutInstanceError> {
    for directory in working_directory.ancestors() {
        let git_directory = directory.join(".git");
        let metadata = match fs::symlink_metadata(&git_directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(GitCheckoutInstanceError::new(
                    "worktree_path_unavailable",
                    format!("could not inspect checkout location: {error}"),
                ));
            }
        };
        if metadata.is_dir() {
            // A primary .git directory with no common-directory indirection has
            // no linked-checkout membership to retain. Starting a process here
            // must not depend on Git understanding its repository format.
            match fs::symlink_metadata(git_directory.join("commondir")) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Ok(_) => {}
                Err(error) => {
                    return Err(GitCheckoutInstanceError::new(
                        "worktree_path_unavailable",
                        format!("could not inspect checkout common directory: {error}"),
                    ));
                }
            }
        }
        let location = super::super::locate_checkout(directory)?;
        let checkout = std::path::PathBuf::from(&location.canonical_path);
        let git_dir = super::super::canonical_git_path(
            &checkout,
            &["rev-parse", "--path-format=absolute", "--absolute-git-dir"],
            "checkout Git directory",
        )?;
        if git_dir == Path::new(&location.git_common_dir) {
            return Ok(None);
        }
        let repository = super::super::registered_worktree_paths(&checkout)?
            .into_iter()
            .next()
            .ok_or_else(|| {
                GitCheckoutInstanceError::new(
                    "worktree_not_registered",
                    "linked checkout has no registered repository root",
                )
            })?;
        return Ok(Some((repository, checkout)));
    }
    Ok(None)
}

fn registration_directory(
    working_directory: &Path,
) -> Result<TrustedLocator, GitCheckoutInstanceError> {
    let working_directory = TrustedLocator::parse_path(working_directory, "working directory")
        .map_err(use_error_as_instance)?;
    let canonical = match dunce::canonicalize(working_directory.as_path()) {
        Ok(canonical) => canonical,
        // A retained registration can outlive its directory. Preserve exact
        // lifecycle replay so a removed claim is refused by its Git authority.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            working_directory.as_path().to_path_buf()
        }
        Err(error) => {
            return Err(GitCheckoutInstanceError::new(
                "worktree_path_unavailable",
                format!("could not resolve working directory: {error}"),
            ));
        }
    };
    TrustedLocator::parse_path(&canonical, "working directory").map_err(use_error_as_instance)
}

/// Freeze a working directory's linked checkout without admitting a user of it.
/// Product lifecycles can persist this selection before their first claim. The
/// existing instance token may be materialized; no membership claim is created.
pub fn capture_git_checkout_registration(
    working_directory: &Path,
) -> Result<Option<GitCheckoutRegistrationV1>, GitCheckoutInstanceError> {
    let working_directory = registration_directory(working_directory)?;
    capture_registration(working_directory.as_path())
}

fn capture_registration(
    working_directory: &Path,
) -> Result<Option<GitCheckoutRegistrationV1>, GitCheckoutInstanceError> {
    let Some((repository, checkout)) = linked_checkout(working_directory)? else {
        return Ok(None);
    };
    Ok(Some(GitCheckoutRegistrationV1 {
        instance: super::super::capture_git_checkout_instance_at(&repository, &checkout)?,
        repository_path: path_string(&repository, "repository path")?,
    }))
}

/// The caller's durable registration operation is also its exact claim identity.
pub fn claim_git_checkout_registration(
    working_directory: &Path,
    registration_id: &OperationIdV1,
    expected: Option<&GitCheckoutRegistrationV1>,
) -> Result<Option<GitCheckoutRegistrationV1>, GitCheckoutInstanceError> {
    let working_directory = registration_directory(working_directory)?;
    let registration = match expected {
        Some(registration) => {
            if !working_directory
                .as_path()
                .starts_with(&registration.instance.canonical_path)
            {
                return Err(GitCheckoutInstanceError::new(
                    "worktree_identity_changed",
                    "working directory is outside the frozen checkout registration",
                ));
            }
            registration.clone()
        }
        None => {
            let Some(registration) = capture_registration(working_directory.as_path())? else {
                return Ok(None);
            };
            registration
        }
    };
    let request = prepare_request(&GitCheckoutUseRequestV1 {
        schema_version: GIT_CHECKOUT_USE_SCHEMA_VERSION_V1,
        repository_path: registration.repository_path.clone(),
        operation_id: registration_id.clone(),
        action: GitCheckoutUseActionV1::Claim {
            instance: registration.instance.clone(),
            owner_id: registration_id.clone(),
        },
    })
    .map_err(use_error_as_instance)?;
    let loaded = read_state(&request.authority).map_err(use_error_as_instance)?;
    let request = request
        .for_registration(loaded.as_ref().map(|loaded| &loaded.state))
        .map_err(use_error_as_instance)?;
    apply_loaded_request(request, loaded).map_err(use_error_as_instance)?;
    Ok(Some(registration))
}

fn current_registration_state(
    registration: &GitCheckoutRegistrationV1,
) -> Result<Option<(Authority, LoadedState)>, GitCheckoutInstanceError> {
    let repository = TrustedLocator::parse(&registration.repository_path, "repository path")
        .map_err(use_error_as_instance)?;
    let instance = ValidatedGitCheckoutInstance::parse(&registration.instance)?;
    let (authority, instance_digest) =
        Authority::for_validated_instance(&repository, &instance).map_err(use_error_as_instance)?;
    let Some(loaded) = read_state(&authority).map_err(use_error_as_instance)? else {
        return Ok(None);
    };
    if loaded.state.phase() == Phase::Removed
        || loaded.state.instance_digest() != Some(&instance_digest)
    {
        return Ok(None);
    }
    Ok(Some((authority, loaded)))
}

/// Observe exact current membership without reserving removal or mutating Git.
/// A subsequent removal still needs its own authoritative admission.
pub fn read_git_checkout_claims(
    registration: &GitCheckoutRegistrationV1,
) -> Result<Vec<GitCheckoutUseClaimV1>, GitCheckoutInstanceError> {
    let Some((_, loaded)) = current_registration_state(registration)? else {
        return Ok(Vec::new());
    };
    active_claims(&loaded.state).map_err(use_error_as_instance)
}

/// What this authority knows about one exact checkout generation when a
/// finished checkout is offered back to the disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReclaimMembership {
    /// This authority did not create the generation: it was adopted, made
    /// outside the product, or replaced since.
    NotCreated,
    /// Created here, and a claim, a retained working directory or an
    /// unfinished removal still holds it.
    Held,
    /// Created here, and nothing holds it.
    Idle,
}

fn membership_of_state(state: &State, has_working_directory_claim: bool) -> ReclaimMembership {
    let created = match &state.lifecycle {
        Lifecycle::Active { creation, .. } | Lifecycle::Removing { creation, .. } => {
            creation.is_some()
        }
        Lifecycle::Creating(_) | Lifecycle::Removed(_) => false,
    };
    if !created {
        return ReclaimMembership::NotCreated;
    }
    if state.phase() != Phase::Active
        || state.claims.values().any(Claim::is_active)
        || has_working_directory_claim
    {
        return ReclaimMembership::Held;
    }
    ReclaimMembership::Idle
}

/// Observe without reserving removal: a removal still needs its own admission,
/// which fences the same claims again.
pub(crate) fn reclaim_membership(
    registration: &GitCheckoutRegistrationV1,
) -> Result<ReclaimMembership, GitCheckoutInstanceError> {
    let Some((_, loaded)) = current_registration_state(registration)? else {
        return Ok(ReclaimMembership::NotCreated);
    };
    let checkout = Path::new(&registration.instance.canonical_path);
    let has_dir_claim = !read_working_directory_claims(checkout)?.is_empty();
    Ok(membership_of_state(&loaded.state, has_dir_claim))
}

/// Read-only batch snapshot of every checkout-use ref in one repository plus
/// all retained working-directory claims, loaded once at the start of a storage
/// or reclaim scan (#4806). Never used to admit a removal: `reclaim_checkout`
/// always re-reads live state and acquires an authoritative permit.
pub(crate) struct ReclaimSnapshot {
    repository: std::path::PathBuf,
    git_common_dir: std::path::PathBuf,
    git_common_dir_string: String,
    format: ObjectFormat,
    blobs: std::collections::HashMap<String, Result<Vec<u8>, GitCheckoutUseError>>,
    retained_dirs: std::collections::BTreeMap<String, std::path::PathBuf>,
}

impl ReclaimSnapshot {
    pub(crate) fn load(
        repository: &Path,
        git_common_dir: &Path,
        scan: crate::GitCheckoutScan<'_>,
    ) -> Result<Self, GitCheckoutInstanceError> {
        let format = detect_object_format_in(repository, scan).map_err(use_error_as_instance)?;
        let blobs =
            load_all_state_blobs(repository, format, scan).map_err(use_error_as_instance)?;
        let retained_dirs = directory_use::snapshot_retained_directories(scan)?;
        let git_common_dir_string = path_string(git_common_dir, "Git common directory")?;
        Ok(Self {
            repository: repository.to_path_buf(),
            git_common_dir: git_common_dir.to_path_buf(),
            git_common_dir_string,
            format,
            blobs,
            retained_dirs,
        })
    }

    pub(crate) fn has_working_directory_claim(&self, checkout: &Path) -> bool {
        self.retained_dirs
            .values()
            .any(|cwd| cwd.starts_with(checkout))
    }

    fn decoded_state(
        &self,
        instance: &GitCheckoutInstanceV1,
    ) -> Result<Option<State>, GitCheckoutInstanceError> {
        let validated = ValidatedGitCheckoutInstance::parse(instance)?;
        let instance = validated.as_instance();
        if self.git_common_dir_string != instance.git_common_dir {
            return Err(use_error_as_instance(instance_conflict()));
        }
        let path_digest =
            digest_fields_local(self.format, PATH_DOMAIN, &[&instance.canonical_path])
                .map_err(use_error_as_instance)?;
        let Some(blob_result) = self.blobs.get(&path_digest) else {
            return Ok(None);
        };
        let bytes = match blob_result {
            Ok(bytes) => bytes,
            Err(error) => return Err(use_error_as_instance(error.clone())),
        };
        let authority = Authority::from_snapshot(
            self.repository.clone(),
            self.git_common_dir.clone(),
            instance.canonical_path.clone(),
            path_digest,
            self.format,
        );
        let state = decode_state(&authority, bytes).map_err(use_error_as_instance)?;
        let instance_digest = digest_fields_local(
            self.format,
            INSTANCE_DOMAIN,
            &[
                &instance.schema_version.to_string(),
                &instance.canonical_path,
                &instance.git_common_dir,
                &instance.git_dir,
                &instance.instance_token,
            ],
        )
        .map_err(use_error_as_instance)?;
        if state.phase() == Phase::Removed || state.instance_digest() != Some(&instance_digest) {
            return Ok(None);
        }
        Ok(Some(state))
    }

    /// Equivalent to `reclaim_membership`, answered from the preloaded snapshot
    /// with zero Git subprocesses and zero file locks.
    pub(crate) fn reclaim_membership(
        &self,
        instance: &GitCheckoutInstanceV1,
        holders: Option<&mut crate::GitCheckoutHolders>,
    ) -> Result<ReclaimMembership, GitCheckoutInstanceError> {
        let Some(state) = self.decoded_state(instance)? else {
            return Ok(ReclaimMembership::NotCreated);
        };
        let checkout = Path::new(&instance.canonical_path);
        let membership = membership_of_state(&state, self.has_working_directory_claim(checkout));
        if membership == ReclaimMembership::Held
            && let Some(holders) = holders
        {
            let claims = holders.entry(instance.canonical_path.clone()).or_default();
            claims.extend(
                active_claims(&state)
                    .map_err(use_error_as_instance)?
                    .into_iter()
                    .map(|claim| claim.claim_id),
            );
            claims.extend(
                self.retained_dirs
                    .iter()
                    .filter(|(_, cwd)| cwd.starts_with(checkout))
                    .filter_map(|(id, _)| OperationIdV1::new(id.clone()).ok()),
            );
        }
        Ok(membership)
    }

    /// Whether an adopted or product-created checkout has active claims or is
    /// leaving the active phase in the preloaded snapshot (used by build-output
    /// reclaim scanning).
    pub(crate) fn has_active_checkout_claims(
        &self,
        instance: &GitCheckoutInstanceV1,
    ) -> Result<bool, GitCheckoutInstanceError> {
        let Some(state) = self.decoded_state(instance)? else {
            return Ok(false);
        };
        Ok(state.phase() != Phase::Active || state.claims.values().any(Claim::is_active))
    }
}

/// Path to the loose Git reference holding this checkout's authority state,
/// used to observe when its last claim was updated.
pub(crate) fn authority_ref_path(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
) -> Option<std::path::PathBuf> {
    let repository = TrustedLocator::parse(
        &path_string(repository, "repository path").ok()?,
        "repository path",
    )
    .ok()?;
    let validated = ValidatedGitCheckoutInstance::parse(instance).ok()?;
    let (authority, _) = Authority::for_validated_instance(&repository, &validated).ok()?;
    Some(authority.git_common_dir.join(&authority.reference))
}

/// Current persisted revision of this checkout's authority state, used to
/// prove no claim or release occurred between pre-check and permit admission.
pub(crate) fn authority_state_revision(
    repository: &Path,
    instance: &GitCheckoutInstanceV1,
) -> Option<u64> {
    let registration = GitCheckoutRegistrationV1 {
        repository_path: path_string(repository, "repository path").ok()?,
        instance: instance.clone(),
    };
    let (_, loaded) = current_registration_state(&registration).ok()??;
    Some(loaded.state.revision)
}

/// Retire only this registration. Legacy registrations and an already retired
/// claim require no write; a same-path successor belongs to its own registration.
pub fn release_git_checkout_registration(
    registration: &GitCheckoutRegistrationV1,
    registration_id: &OperationIdV1,
    operation_id: &OperationIdV1,
) -> Result<(), GitCheckoutInstanceError> {
    let Some((authority, loaded)) = current_registration_state(registration)? else {
        return Ok(());
    };
    let Some(claim) = loaded.state.claims.get(registration_id.as_str()) else {
        return Ok(());
    };
    if !claim.is_active() {
        return Ok(());
    }
    apply_git_checkout_use(&GitCheckoutUseRequestV1 {
        schema_version: GIT_CHECKOUT_USE_SCHEMA_VERSION_V1,
        repository_path: path_string(&authority.repository, "repository path")?,
        operation_id: operation_id.clone(),
        action: GitCheckoutUseActionV1::Release {
            instance: registration.instance.clone(),
            claim_id: registration_id.clone(),
        },
    })
    .map_err(use_error_as_instance)?;
    Ok(())
}
