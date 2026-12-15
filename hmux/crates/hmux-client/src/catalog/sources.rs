use super::*;

impl LocalSessionCatalog {
    #[must_use]
    pub fn discovery_root(&self) -> &Path {
        &self.discovery_root
    }

    /// Configured lookup roots, including roots that no longer exist. Their
    /// paths identify discovery namespaces, not process or mutation authority.
    pub fn discovery_paths(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.discovery_root.as_path())
            .chain(self.read_only_discovery_roots.iter().map(PathBuf::as_path))
    }

    /// Visit every session record of every configured root, Starting sessions
    /// and records this build cannot read included. See
    /// [`DiscoveryRoot::visit_session_records`] for what counts as a record.
    ///
    /// A root that does not exist holds no sessions. A root that is a symlink,
    /// or that is missing only because a link on its way does not resolve (a
    /// Dure home on a volume that is not mounted), is reported unreadable: it
    /// says nothing about whether its Hosts exited.
    pub fn visit_session_records(
        &self,
        mut observe: impl FnMut(hmux_host::local_discovery::SessionRecord),
    ) -> Result<(), ClientError> {
        use hmux_host::local_discovery::SessionRecord;
        for path in self.discovery_paths() {
            match std::fs::symlink_metadata(path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    observe(SessionRecord::Unreadable(path.to_path_buf()));
                    continue;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if behind_unresolved_link(path) {
                        observe(SessionRecord::Unreadable(path.to_path_buf()));
                    }
                    continue;
                }
                Err(error) => {
                    return Err(ClientError::Discovery(DiscoveryError::Io {
                        operation: "inspect discovery root",
                        path: path.to_path_buf(),
                        source: error,
                    }));
                }
            }
            DiscoveryRoot::open(path)?.visit_session_records(&mut observe)?;
        }
        Ok(())
    }

    /// Follow an exact completed runtime edge without changing the caller's
    /// creation namespace or dropping its legacy lookup roots. This is derived
    /// observation scope, not another configured discovery root or stop permit.
    #[cfg(feature = "local-runtime")]
    #[must_use]
    pub fn including_completed_standalone_target(
        &self,
        target: &crate::CompletedStandaloneTarget,
    ) -> Self {
        let mut catalog = self.clone();
        let root = target.receipt().discovery_root();
        if !catalog.discovery_paths().any(|path| path == root) {
            catalog.read_only_discovery_roots.push(root.to_path_buf());
        }
        catalog
    }

    pub(super) fn open_path_if_present(path: &Path) -> Result<Option<DiscoveryRoot>, ClientError> {
        match path.try_exists() {
            Ok(false) => Ok(None),
            Ok(true) => DiscoveryRoot::open(path)
                .map(Some)
                .map_err(ClientError::from),
            Err(error) => Err(ClientError::Discovery(DiscoveryError::Io {
                operation: "inspect discovery root",
                path: path.to_path_buf(),
                source: error,
            })),
        }
    }

    #[cfg(feature = "local-runtime")]
    pub(super) fn mutation_source<'a>(
        &'a self,
        expected: &'a LocalSession,
        mutation: ExactSourceMutation,
    ) -> Result<&'a Path, ClientError> {
        let source = expected.discovery_root().unwrap_or(&self.discovery_root);
        if source == self.discovery_root {
            return Ok(source);
        }
        if !self
            .read_only_discovery_roots
            .iter()
            .any(|root| root == source)
            || !matches!(
                mutation,
                ExactSourceMutation::ConfirmedRetirement | ExactSourceMutation::ManagedStop
            )
        {
            let descriptor = expected.descriptor();
            return Err(ClientError::ReadOnlyDiscoveryRoot {
                session_id: descriptor.session_id.clone(),
                workspace_id: descriptor.workspace_id.clone(),
            });
        }
        Ok(source)
    }
}

/// Whether the nearest entry on `path`'s way that exists is a link that does
/// not resolve, so `path` is missing for that reason rather than never made.
fn behind_unresolved_link(path: &Path) -> bool {
    path.ancestors()
        .find_map(|ancestor| {
            std::fs::symlink_metadata(ancestor)
                .ok()
                .map(|m| (ancestor, m))
        })
        .is_some_and(|(ancestor, metadata)| {
            metadata.file_type().is_symlink() && std::fs::metadata(ancestor).is_err()
        })
}
