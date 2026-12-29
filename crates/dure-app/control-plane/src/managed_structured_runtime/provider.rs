use dure_app::ProviderPermissionModeV1;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ManagedProviderKind {
    Codex,
    OpenCode,
    Pi,
    /// Antigravity's `agy`, over the Agent Client Protocol (#1925).
    Antigravity,
}

impl ManagedProviderKind {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Antigravity => "antigravity",
        }
    }

    /// The program its runtime starts, looked up on the backend's PATH.
    pub(crate) fn program(self) -> &'static str {
        match self {
            Self::Antigravity => "agy",
            Self::Codex | Self::OpenCode | Self::Pi => self.id(),
        }
    }

    pub(super) fn process_namespace(self) -> &'static str {
        match self {
            Self::Codex => "codex-app-server",
            Self::OpenCode => "opencode-server",
            Self::Pi => "pi-rpc",
            Self::Antigravity => "agy-acp",
        }
    }

    pub(super) fn credential_home(self, environment: &ProviderStateEnvironment) -> Option<PathBuf> {
        match self {
            Self::Codex => environment.values().get("CODEX_HOME").map(PathBuf::from),
            // OpenCode uses its own provider credentials in the default home.
            // A credential-reference profile has no reviewed overlay contract.
            Self::OpenCode | Self::Pi => None,
            // A Dure account is the folder its account row names.
            Self::Antigravity => dure_app::provider_account_invocation_v1(self.id())
                .and_then(|invocation| invocation.selected_account(environment.values()))
                .map(Path::to_path_buf),
        }
    }

    pub(super) async fn attach<S: AgentTimelineStore + 'static>(
        self,
        binding: &AgentInteractionBindingV1,
        endpoint: &Path,
        cwd: &Path,
        login: AttachLogin<'_>,
        settings: &ProviderTurnSettings,
        service: Arc<AgentConversationService<S>>,
    ) -> Result<AttachedProviderConnection, Error> {
        match self {
            Self::Codex => {
                crate::codex_structured_connection::attach(
                    binding, endpoint, cwd, login, settings, service,
                )
                .await
            }
            // Pi runs only on its own default login (`credential_home`), which
            // no attach checks and no launch can find failed, so `login` only
            // says how long it may take.
            Self::Pi => {
                crate::pi_timeline_bridge::attach(binding, endpoint, cwd, login, settings, service)
                    .await
            }
            Self::OpenCode | Self::Antigravity => {
                crate::acp_timeline_bridge::attach(binding, endpoint, cwd, login, settings, service)
                    .await
            }
        }
    }
}

/// The program a Chat runtime starts: a name looked up on the backend's PATH,
/// or an absolute path. It is looked up for each use and never kept, because
/// people install and upgrade a provider while the backend runs, and an
/// upgrade can delete the versioned directory an earlier lookup found.
#[derive(Clone, Debug)]
pub(crate) struct ManagedProviderExecutable {
    pub(crate) kind: ManagedProviderKind,
    program: PathBuf,
}

impl ManagedProviderExecutable {
    pub(crate) fn new(kind: ManagedProviderKind, program: impl Into<PathBuf>) -> Self {
        Self {
            kind,
            program: program.into(),
        }
    }

    /// A provider this host does not have.
    #[cfg(test)]
    pub(crate) fn missing(kind: ManagedProviderKind) -> Self {
        Self::new(kind, "/dure-test-missing-provider")
    }

    /// The program as it is installed now, checked through its resolved file.
    /// The path is where it was found, which an upgrade keeps, so a create
    /// that is retried after one still asks for the same command.
    pub(super) fn current(&self) -> Result<PathBuf, Error> {
        self.lookup().ok_or_else(|| {
            unavailable().with_detail(Some(format!(
                "{} executable is unavailable",
                self.kind.id()
            )))
        })
    }

    fn lookup(&self) -> Option<PathBuf> {
        let found = crate::resolve_provider_executable(self.program.to_str()?).ok()?;
        let resolved = exact_executable(&found).ok()?;
        Some(match self.kind {
            ManagedProviderKind::Codex => native_codex(&resolved).unwrap_or(found),
            ManagedProviderKind::OpenCode
            | ManagedProviderKind::Pi
            | ManagedProviderKind::Antigravity => found,
        })
    }

    pub(super) fn command(
        &self,
        launcher: &Path,
        files: &RuntimeFiles,
        binding: &AgentInteractionBindingV1,
        settings: &ProviderTurnSettings,
    ) -> Result<Vec<String>, Error> {
        let executable = self.current()?;
        let mut command = vec![launcher.to_string_lossy().into_owned()];
        match self.kind {
            ManagedProviderKind::Codex => {
                command.extend([
                    "codex-connection-driver".into(),
                    "--endpoint".into(),
                    files.endpoint.to_string_lossy().into_owned(),
                ]);
                #[cfg(unix)]
                command.extend([
                    "--upstream".into(),
                    files.upstream.to_string_lossy().into_owned(),
                ]);
                command.extend([
                    "--".into(),
                    executable.to_string_lossy().into_owned(),
                    "app-server".into(),
                ]);
                // On Windows the driver chooses where its Codex listens.
                #[cfg(unix)]
                command.extend([
                    "--listen".into(),
                    format!("unix://{}", files.upstream.to_string_lossy()),
                ]);
            }
            ManagedProviderKind::Pi => {
                let session = crate::pi_session_client::SessionId::for_binding(binding)
                    .map_err(|_| invalid())?;
                command.extend([
                    "pi-connection-driver".into(),
                    "--agent".into(),
                    binding.agent_id.to_string(),
                    "--endpoint".into(),
                    files.endpoint.to_string_lossy().into_owned(),
                    "--".into(),
                    executable.to_string_lossy().into_owned(),
                    "--mode".into(),
                    "rpc".into(),
                    if binding.provider_conversation_ref.is_some() {
                        "--session".into()
                    } else {
                        "--session-id".into()
                    },
                    session.as_str().into(),
                ]);
                if let Some(model) = &settings.model {
                    command.extend(["--model".into(), model.as_str().into()]);
                }
                if let Some(effort) = &settings.effort {
                    command.extend(["--thinking".into(), effort.as_str().into()]);
                }
            }
            // OpenCode keeps the conversation too. It opens a loopback server
            // for itself, which only the driver's secret keeps other local
            // processes out of, and it has no permission modes, so the driver
            // gives the approvals the launch's mode allows.
            ManagedProviderKind::OpenCode => {
                command.push("acp-connection-driver".into());
                let allowed = match settings.permission_mode {
                    ProviderPermissionModeV1::Default | ProviderPermissionModeV1::Plan => None,
                    ProviderPermissionModeV1::AutoEdit => Some("edits"),
                    ProviderPermissionModeV1::SkipPermissions => Some("everything"),
                };
                if let Some(allowed) = allowed {
                    command.extend(["--allow".into(), allowed.into()]);
                }
                command.extend([
                    "--secret".into(),
                    "OPENCODE_SERVER_PASSWORD".into(),
                    "--agent".into(),
                    binding.agent_id.to_string(),
                    "--endpoint".into(),
                    files.endpoint.to_string_lossy().into_owned(),
                    "--".into(),
                    executable.to_string_lossy().into_owned(),
                    "acp".into(),
                ]);
            }
            // The driver moves agy onto the launch's Dure account, if any,
            // and agy keeps the conversation: the bridge opens or loads it.
            ManagedProviderKind::Antigravity => {
                command.extend([
                    "acp-connection-driver".into(),
                    "--account".into(),
                    self.kind.id().into(),
                    "--agent".into(),
                    binding.agent_id.to_string(),
                    "--endpoint".into(),
                    files.endpoint.to_string_lossy().into_owned(),
                    "--".into(),
                    executable.to_string_lossy().into_owned(),
                    "acp".into(),
                ]);
                if settings.bypasses_approvals() {
                    command.push("--dangerously-skip-permissions".into());
                }
            }
        }
        Ok(command)
    }
}

/// The program npm's `codex.js` starts, when `wrapper` is that script and the
/// program is installed beside it.
pub(super) fn native_codex(wrapper: &Path) -> Option<PathBuf> {
    if wrapper.file_name()? != "codex.js" {
        return None;
    }
    let (package, target) = native_codex_package()?;
    let candidate = wrapper
        .parent()?
        .parent()?
        .join("node_modules")
        .join("@openai")
        .join(package)
        .join("vendor")
        .join(target)
        .join("bin")
        .join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    exact_executable(&candidate).ok()
}

fn native_codex_package() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(("codex-darwin-arm64", "aarch64-apple-darwin")),
        ("macos", "x86_64") => Some(("codex-darwin-x64", "x86_64-apple-darwin")),
        ("linux", "aarch64") => Some(("codex-linux-arm64", "aarch64-unknown-linux-musl")),
        ("linux", "x86_64") => Some(("codex-linux-x64", "x86_64-unknown-linux-musl")),
        ("windows", "aarch64") => Some(("codex-win32-arm64", "aarch64-pc-windows-msvc")),
        ("windows", "x86_64") => Some(("codex-win32-x64", "x86_64-pc-windows-msvc")),
        _ => None,
    }
}
