//! One private Hmux generation for the conversation and another read-only
//! view. Never rediscover a terminal by name or type into a shared pane.
use super::{CommandError, Duration, ManagedStructuredRuntimeConfiguration, Path, screen::lost};
use hmux_client::{
    LocalSession, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION, ManagedCreateRequest,
    ManagedSessionCreator, PermissionMode, ProviderStateEnvironment, TerminalSurfaceAccess,
    TerminalSurfaceAttachment,
};

pub(super) enum Launcher {
    Hmux(Box<ManagedStructuredRuntimeConfiguration>),
    #[cfg(test)]
    Fixture,
}

pub(super) enum Input {
    Submit(String),
    Escape,
    Interrupt,
}

pub(super) enum Terminal {
    Hmux(Box<Owned>),
    #[cfg(test)]
    Fixture(Box<super::tests::Fixture>),
}

pub(super) struct Owned {
    session: LocalSession,
    configuration: ManagedStructuredRuntimeConfiguration,
}

impl Drop for Owned {
    fn drop(&mut self) {
        // Releasing our local client says nothing about the remote turn.
        let configuration = self.configuration.clone();
        let descriptor = self.session.descriptor().clone();
        tokio::spawn(async move {
            let _ = super::super::stop_exact(&configuration, &descriptor).await;
        });
    }
}

// Hmux passes the selected account folder, while this CLI also needs
// its provider-specific folder argument and file-token storage mode.
pub(super) fn account_command(
    program: Vec<String>,
    login: &ProviderStateEnvironment,
) -> Result<Vec<String>, CommandError> {
    let invocation = dure_app::provider_account_invocation_v1("antigravity").ok_or_else(lost)?;
    let folder = invocation
        .selected_account(login.values())
        .ok_or_else(lost)?;
    let mut command = vec!["/usr/bin/env".to_string()];
    command.extend(
        invocation
            .environment()
            .iter()
            .map(|(key, value)| format!("{key}={value}")),
    );
    let mut args = program.into_iter();
    command.push(args.next().ok_or_else(lost)?);
    for arg in invocation.arguments(folder) {
        command.push(arg.into_string().map_err(|_| lost())?);
    }
    command.extend(args);
    Ok(command)
}

impl Launcher {
    pub(super) async fn launch(
        &self,
        cwd: &Path,
        workspace: &str,
        id: &str,
        command: Vec<String>,
        login: ProviderStateEnvironment,
    ) -> Result<Terminal, CommandError> {
        let configuration = match self {
            Self::Hmux(configuration) => *configuration.clone(),
            #[cfg(test)]
            Self::Fixture => {
                return super::tests::Fixture::launch(cwd, command)
                    .map(Box::new)
                    .map(Terminal::Fixture);
            }
        };
        let command = account_command(command, &login)?;
        let request = ManagedCreateRequest::new(
            format!("remote-create-{id}"),
            format!("remote-{id}"),
            workspace,
            "antigravity",
            PermissionMode::Default,
            cwd,
            command,
            42,
            142,
        )
        .and_then(|request| {
            request.with_required_managed_stop_request_version(
                MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
            )
        })
        .and_then(|request| request.with_provider_state_environment(login))
        .map_err(|_| lost())?;
        tokio::task::spawn_blocking(move || {
            let created = ManagedSessionCreator::new(&configuration.hmux_runtime)
                .with_discovery_root(&configuration.discovery_root)
                .create(request)
                .map_err(|_| lost())?;
            Ok(Terminal::Hmux(Box::new(Owned {
                session: created.session().clone(),
                configuration,
            })))
        })
        .await
        .map_err(|_| lost())?
    }
}

impl Terminal {
    // The startup deadline bounds repaints after a menu command.
    pub(super) async fn changed(&mut self, previous: &str) -> Result<String, CommandError> {
        loop {
            let current = self.read().await?;
            if !current.trim().is_empty() && current != previous {
                return Ok(current);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub(super) async fn read(&mut self) -> Result<String, CommandError> {
        let session = match self {
            Self::Hmux(owned) => owned.session.clone(),
            #[cfg(test)]
            Self::Fixture(fixture) => return fixture.read().await,
        };
        tokio::task::spawn_blocking(move || {
            let surface = attach(&session, TerminalSurfaceAccess::ReadOnly)?;
            let text = surface.current_frame().text().to_owned();
            let _ = surface.detach();
            Ok(text)
        })
        .await
        .map_err(|_| lost())?
    }

    pub(super) async fn send(
        &mut self,
        expected: String,
        input: Input,
    ) -> Result<(), CommandError> {
        let session = match self {
            Self::Hmux(owned) => owned.session.clone(),
            #[cfg(test)]
            Self::Fixture(fixture) => return fixture.send(expected, input).await,
        };
        tokio::task::spawn_blocking(move || {
            let mut surface = attach(&session, TerminalSurfaceAccess::Writer)?;
            let result = if surface.current_frame().text() != expected {
                Err(lost())
            } else {
                match input {
                    Input::Submit(text) => {
                        // The helper can fall back on older hosts. Require the
                        // guarded operation before giving it any text.
                        if surface.supports_draft_guarded_keys(&[]) {
                            surface
                                .send_draft_guarded_command_input_confirmed(
                                    text,
                                    true,
                                    Duration::ZERO,
                                    Duration::from_secs(3),
                                )
                                .ok()
                                .filter(|r| r.atomic() && r.draft_guarded())
                                .map(|_| ())
                                .ok_or_else(lost)
                        } else {
                            Err(lost())
                        }
                    }
                    Input::Escape => session.send_input(vec![27]).map(drop).map_err(|_| lost()),
                    Input::Interrupt => session.send_input(vec![3]).map(drop).map_err(|_| lost()),
                }
            };
            let _ = surface.detach();
            result
        })
        .await
        .map_err(|_| lost())?
    }
}

fn attach(
    session: &LocalSession,
    access: TerminalSurfaceAccess,
) -> Result<TerminalSurfaceAttachment, CommandError> {
    let options = TerminalSurfaceAttachment::connection_options(access, None);
    session
        .connect_with_options(options)
        .and_then(TerminalSurfaceAttachment::from_connection)
        .map_err(|_| lost())
}
