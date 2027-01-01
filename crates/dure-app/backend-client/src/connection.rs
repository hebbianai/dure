//! One persistent connection to a backend: its local socket, or an SSH child
//! running the backend's gateway, with bounded request and response frames.
mod server_apps;
pub use server_apps::*;
mod server_once;
pub use server_once::*;

use std::path::Path;
use std::process::{ExitStatus, Stdio};

use dure_app_protocol::BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1;
use hebbian_bounded_process::without_console_window;
use serde_json::json;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::task::JoinSet;
use tokio::time::{Duration, Instant, timeout_at};

use crate::local_stream::LocalStream;
use crate::peer::BackendProgram;
use crate::pinned_keys::{PinnedKey, pinned_copy};
use crate::{
    AppCheckV1, DureBackendTransportError, MAX_RESPONSE_BYTES, ProfileEndpoint, ProfileTransport,
    RuntimeConfig, SelectedProfile, ssh, ssh_arguments, ssh_references, ssh_route,
    ssh_script_arguments,
};

/// Keep draining stderr while ssh exchanges frames. Dropping the connection
/// cancels the reader even if another process inherited the pipe.
pub struct SshChild {
    process: Child,
    stderr: JoinSet<Option<Refused>>,
    /// Held to one of the profile's keys, so another may still be the server's.
    may_try_another_key: bool,
    profile_id: String,
    app_host_id: Option<String>,
}

#[cfg(all(test, unix))]
impl SshChild {
    /// Wait for SSH to exit before reading a reply still in its pipe.
    pub(crate) async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.process.wait().await
    }
}

/// Why `ssh` ended before the server's command started.
#[derive(Clone, Copy)]
enum Refused {
    /// The server took none of the keys offered.
    Login,
    /// The server showed none of the keys the profile pins.
    ServerKey,
}

/// Remember just a match, even across reads. Never collect diagnostics,
/// which may name private files or contain arbitrary server output.
async fn refusal(mut stderr: tokio::process::ChildStderr) -> Option<Refused> {
    const SAID: [(&[u8], Refused); 3] = [
        (b"Permission denied (", Refused::Login),
        (b"Too many authentication failures", Refused::Login),
        (b"Host key verification failed.", Refused::ServerKey),
    ];
    let mut prefixes = [0; SAID.len()];
    let mut refused = None;
    let mut buffer = [0; 4096];
    while let Ok(n) = stderr.read(&mut buffer).await {
        if n == 0 {
            break;
        }
        if refused.is_some() {
            continue;
        }
        refused = SAID
            .iter()
            .zip(&mut prefixes)
            .find_map(|((phrase, refused), matched)| {
                for &byte in &buffer[..n] {
                    if byte == phrase[*matched] {
                        *matched += 1;
                        if *matched == phrase.len() {
                            return Some(*refused);
                        }
                    } else {
                        *matched = usize::from(byte == phrase[0]);
                    }
                }
                None
            });
    }
    refused
}

pub enum PersistentConnection {
    Local(BufReader<LocalStream>),
    Ssh {
        child: Box<SshChild>,
        #[cfg(not(all(test, unix)))]
        stdin: tokio::process::ChildStdin,
        // Unit tests can substitute a writer that fails partway through a frame.
        #[cfg(all(test, unix))]
        stdin: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
        stdout: BufReader<ChildStdout>,
        materials: Option<ssh_references::PinnedSshReferences>,
        /// Whether the child runs the host's gateway, whose exit status can
        /// say that the backend the profile pins was replaced.
        gateway: bool,
    },
}

/// How long an SSH child that stopped taking or giving frames has to report
/// how it ended.
const ENDED_STATUS_WAIT: Duration = Duration::from_secs(1);

/// What a POSIX login shell exits with when the command it was given isn't
/// there. ssh passes it on, and its own failures exit 255.
const COMMAND_NOT_FOUND_EXIT_STATUS: i32 = 127;

/// The error for an SSH child that stopped taking or giving frames, from how
/// it ended once it says: the route's own refusal, where `materials` still
/// hold one; the gateway's own status for a replaced backend; or a failed
/// connection. One whose login shell found no gateway says so in its details
/// (`gateway: "notFound"`). That is a hint, not proof that no backend is
/// there: a dangling link and a missing library end the same way.
async fn ssh_ended(
    child: &mut SshChild,
    gateway: bool,
    materials: Option<&ssh_references::PinnedSshReferences>,
    message: &str,
) -> DureBackendTransportError {
    let status: Option<ExitStatus> = tokio::time::timeout(ENDED_STATUS_WAIT, child.process.wait())
        .await
        .ok()
        .and_then(Result::ok);
    if let Some(refusal) =
        materials.and_then(|materials| ssh_route::reported_refusal(&materials.route_report()))
    {
        return refusal;
    }
    let code = status.and_then(|status| status.code());
    // Once the first frame released the startup material, login already succeeded.
    if code == Some(255)
        && let Some(materials) = materials
        && let Ok(Some(Ok(Some(refused)))) =
            tokio::time::timeout(ENDED_STATUS_WAIT, child.stderr.join_next()).await
    {
        if matches!(refused, Refused::ServerKey) {
            if child.may_try_another_key {
                return DureBackendTransportError::new("backend_transport_ssh_failed", message);
            }
            return DureBackendTransportError::with_details(
                "backend_transport_ssh_failed",
                &ssh::server_key_refused(&child.profile_id, child.app_host_id.as_deref()),
                Some(json!({ "serverKey": "refused" })),
            );
        }
        #[cfg(windows)]
        if materials.identity_file().is_none()
            && let Some(home) = std::env::home_dir()
            && let Some(passed_over) = ssh::passed_over_default_key(&home)
        {
            return DureBackendTransportError::with_details(
                "backend_transport_ssh_failed",
                &passed_over.message,
                Some(json!({ "login": "denied", "keyFile": "refused" })),
            );
        }
        return DureBackendTransportError::with_details(
            "backend_transport_ssh_failed",
            &ssh::login_failure(
                materials.identity_file().is_some(),
                &child.profile_id,
                child.app_host_id.as_deref(),
            ),
            Some(json!({ "login": "denied" })),
        );
    }
    let details = match code {
        Some(BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1) if gateway => {
            return DureBackendTransportError::backend_replaced();
        }
        Some(COMMAND_NOT_FOUND_EXIT_STATUS) if gateway => Some(json!({ "gateway": "notFound" })),
        _ => None,
    };
    DureBackendTransportError::with_details("backend_transport_ssh_failed", message, details)
}

/// Whether `child` has ended.
fn has_ended(child: &mut SshChild) -> Result<bool, DureBackendTransportError> {
    child
        .process
        .try_wait()
        .map(|status| status.is_some())
        .map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_ssh_failed",
                "the SSH backend process could not be observed",
            )
        })
}

pub fn verify_local_backend_peer(stream: &LocalStream) -> Result<(), DureBackendTransportError> {
    crate::local_stream::serves_this_account(stream).map_err(Into::into)
}

pub async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, DureBackendTransportError> {
    let mut source = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_unavailable",
                "the backend response could not be read",
            )
        })?;
        if available.is_empty() {
            return Err(DureBackendTransportError::new(
                "backend_transport_eof",
                "the backend connection ended before a framed response",
            ));
        }
        let consumed = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |position| position + 1);
        if source.len() + consumed > MAX_RESPONSE_BYTES {
            return Err(DureBackendTransportError::new(
                "backend_transport_output_limit",
                "the backend response exceeded its byte bound",
            ));
        }
        let ended = available[consumed - 1] == b'\n';
        source.extend_from_slice(&available[..consumed]);
        reader.consume(consumed);
        if ended {
            return Ok(source);
        }
    }
}

async fn connect_local(
    path: &Path,
    deadline: Instant,
) -> Result<BufReader<LocalStream>, DureBackendTransportError> {
    let stream = timeout_at(deadline, LocalStream::connect(path))
        .await
        .map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_timeout",
                "the backend connection exceeded its deadline",
            )
        })?
        .map_err(|_| {
            DureBackendTransportError::new(
                "backend_transport_unavailable",
                "the local backend endpoint is unavailable",
            )
        })?;
    verify_local_backend_peer(&stream)?;
    Ok(BufReader::new(stream))
}

/// `request`, a line [`serialize_request_alone`](crate::serialize_request_alone)
/// made, on a connection of its own to this computer's backend, and the
/// answer, read until the backend closes the connection. A server's backend
/// is never sent one.
pub async fn exchange_alone(
    program: &BackendProgram,
    selected: &SelectedProfile,
    request: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, DureBackendTransportError> {
    let (mut reader, path) = connect_alone(selected, deadline).await?;
    before(deadline, async {
        program
            .prove_request(reader.get_ref(), path)
            .ok_or_else(DureBackendTransportError::untrusted_peer)?;
        send(&mut reader, request).await?;
        rest_of_answer(&mut reader, Vec::new()).await
    })
    .await
}

/// As [`exchange_alone`], for `request` with the ID `request_id` that the
/// backend serves once this app has answered it on the same connection. Only
/// this wait for that request's result answers, once, and it sends nothing
/// after that.
pub async fn exchange_answering(
    selected: &SelectedProfile,
    request_id: &str,
    request: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, DureBackendTransportError> {
    let (mut reader, _) = connect_alone(selected, deadline).await?;
    before(deadline, async {
        send(&mut reader, request).await?;
        let mut first = Vec::new();
        let bound = MAX_RESPONSE_BYTES as u64 + 1;
        (&mut reader)
            .take(bound)
            .read_until(b'\n', &mut first)
            .await
            .map_err(|_| unreadable_answer())?;
        if let Some(asked) = AppCheckV1::asked_about(request_id, &first) {
            let answer = asked.answer().line().ok_or_else(unreadable_answer)?;
            send(&mut reader, &answer).await?;
            first.clear();
        }
        rest_of_answer(&mut reader, first).await
    })
    .await
}

async fn connect_alone(
    selected: &SelectedProfile,
    deadline: Instant,
) -> Result<(BufReader<LocalStream>, &Path), DureBackendTransportError> {
    let Some(path) = selected.profile.transport.local_address() else {
        return Err(DureBackendTransportError::new(
            "backend_transport_endpoint_unsupported",
            "the operation goes to this computer's backend alone",
        ));
    };
    let reader = connect_local(path, deadline)
        .await
        .map_err(|error| match error.code() {
            "backend_transport_timeout" | "backend_transport_unavailable" => {
                DureBackendTransportError::new(crate::BACKEND_NOT_CONNECTED, error.message())
            }
            _ => error,
        })?;
    Ok((reader, path))
}

async fn before<T>(
    deadline: Instant,
    exchange: impl Future<Output = Result<T, DureBackendTransportError>>,
) -> Result<T, DureBackendTransportError> {
    timeout_at(deadline, exchange).await.map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_timeout",
            "the backend request exceeded its deadline",
        )
    })?
}

async fn send(
    reader: &mut BufReader<LocalStream>,
    line: &[u8],
) -> Result<(), DureBackendTransportError> {
    let stream = reader.get_mut();
    let written = stream.write_all(line).await;
    written.and(stream.flush().await).map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_unavailable",
            "the local backend request could not be written",
        )
    })
}

fn unreadable_answer() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_unavailable",
        "the backend response could not be read",
    )
}

/// `source` and what follows it until the backend closes the connection.
async fn rest_of_answer(
    reader: &mut BufReader<LocalStream>,
    mut source: Vec<u8>,
) -> Result<Vec<u8>, DureBackendTransportError> {
    let bound = (MAX_RESPONSE_BYTES + 1).saturating_sub(source.len());
    reader
        .take(bound as u64)
        .read_to_end(&mut source)
        .await
        .map_err(|_| unreadable_answer())?;
    if source.len() > MAX_RESPONSE_BYTES {
        return Err(DureBackendTransportError::new(
            "backend_transport_output_limit",
            "the backend response exceeded its byte bound",
        ));
    }
    if source.is_empty() {
        return Err(DureBackendTransportError::new(
            "backend_transport_eof",
            "the backend connection ended before a response",
        ));
    }
    Ok(source)
}

type Arguments = fn(
    &SelectedProfile,
    &Path,
    Option<&Path>,
    Option<&str>,
) -> Result<Vec<String>, DureBackendTransportError>;

/// The `ssh` to `selected`'s server that runs what `arguments` says, and the
/// files it reads, to be kept while it runs.
async fn spawn_ssh(
    selected: &SelectedProfile,
    config: &RuntimeConfig,
    deadline: Instant,
    only_key: Option<&PinnedKey>,
    after_material_open: impl Fn(&Path),
    arguments: Arguments,
) -> Result<(Box<SshChild>, ssh_references::PinnedSshReferences), DureBackendTransportError> {
    let ProfileTransport::Ssh { host, port, .. } = &selected.profile.transport else {
        return Err(DureBackendTransportError::new(
            "backend_transport_endpoint_unsupported",
            "the selected backend endpoint is unsupported",
        ));
    };
    let references = selected.ssh_references.as_ref().ok_or_else(|| {
        DureBackendTransportError::new(
            "backend_transport_reference_unavailable",
            "the backend SSH references are unavailable",
        )
    })?;
    let one_key = only_key.map(|key| {
        let name = ssh_route::profile_known_hosts_name(host, *port);
        pinned_copy(&name, [(key.key_type.as_str(), key.blob.as_str())])
    });
    let materials = ssh_references::pin(references, one_key.as_deref(), after_material_open)?;
    let proxy_command = ssh_route::proxy_command_for(
        selected,
        config.route_command.as_deref(),
        &materials.route_report(),
        deadline,
    )
    .await?;
    let mut command = Command::new(&config.ssh_command);
    command
        .args(arguments(
            selected,
            materials.known_hosts_file(),
            materials.identity_file(),
            proxy_command.as_deref(),
        )?)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    without_console_window(command.as_std_mut());
    let mut process = command.spawn().map_err(|error| {
        let missing = cfg!(windows) && error.kind() == std::io::ErrorKind::NotFound;
        DureBackendTransportError::new(
            "backend_transport_ssh_unavailable",
            if missing {
                "Windows' OpenSSH Client is missing; add it in Settings > System > Optional features, then try again"
            } else {
                "the SSH backend transport could not be started"
            },
        )
    })?;
    let mut stderr = JoinSet::new();
    if let Some(pipe) = process.stderr.take() {
        stderr.spawn(refusal(pipe));
    }
    Ok((
        Box::new(SshChild {
            process,
            stderr,
            may_try_another_key: one_key.is_some(),
            profile_id: selected.profile.id.clone(),
            app_host_id: selected.app_host_id.clone(),
        }),
        materials,
    ))
}

/// The most a script's output may be.
const MAX_SCRIPT_OUTPUT_BYTES: u64 = 4 * 1024;

/// Run `script` in the POSIX shell of the account `selected` logs in as, on the
/// machine that holds `key` and no other. What it printed, once it succeeded.
pub async fn run_script_pinned_to(
    selected: &SelectedProfile,
    config: &RuntimeConfig,
    deadline: Instant,
    key: &PinnedKey,
    script: &str,
) -> Result<String, DureBackendTransportError> {
    let (mut child, materials) = spawn_ssh(
        selected,
        config,
        deadline,
        Some(key),
        |_| {},
        ssh_script_arguments,
    )
    .await?;
    let failed =
        |message: &str| DureBackendTransportError::new("backend_transport_ssh_failed", message);
    let ran = async {
        let mut stdin = child
            .process
            .stdin
            .take()
            .ok_or_else(|| failed("no SSH input"))?;
        let stdout = child
            .process
            .stdout
            .take()
            .ok_or_else(|| failed("no SSH output"))?;
        let mut printed = Vec::new();
        let written = stdin.write_all(script.as_bytes()).await;
        // Its end is what ends the shell.
        drop(stdin);
        let read = stdout
            .take(MAX_SCRIPT_OUTPUT_BYTES)
            .read_to_end(&mut printed)
            .await;
        if written.is_err()
            || read.is_err()
            || !child.process.wait().await.is_ok_and(|end| end.success())
        {
            return Err(ssh_ended(
                &mut child,
                false,
                Some(&materials),
                "a command on the server failed",
            )
            .await);
        }
        String::from_utf8(printed).map_err(|_| failed("the server's answer could not be read"))
    };
    timeout_at(deadline, ran).await.map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_timeout",
            "the command on the server exceeded its deadline",
        )
    })?
}

impl PersistentConnection {
    pub async fn connect(
        selected: &SelectedProfile,
        config: &RuntimeConfig,
        deadline: Instant,
    ) -> Result<Self, DureBackendTransportError> {
        Self::connect_with_material_hook(selected, config, deadline, |_| {}).await
    }

    /// [`Self::connect`], to the machine that holds `key` and no other: of all
    /// that the profile pins, `ssh` is given that one. So once it answers, the
    /// machine there has proved that it holds `key`. A server can write into
    /// anything else `ssh` says of the key it was shown, its log included.
    pub async fn connect_pinned_to(
        selected: &SelectedProfile,
        config: &RuntimeConfig,
        deadline: Instant,
        key: &PinnedKey,
    ) -> Result<Self, DureBackendTransportError> {
        Self::open(selected, config, deadline, Some(key), |_| {}).await
    }

    pub(crate) async fn connect_with_material_hook(
        selected: &SelectedProfile,
        config: &RuntimeConfig,
        deadline: Instant,
        after_material_open: impl Fn(&Path),
    ) -> Result<Self, DureBackendTransportError> {
        Self::open(selected, config, deadline, None, after_material_open).await
    }

    async fn open(
        selected: &SelectedProfile,
        config: &RuntimeConfig,
        deadline: Instant,
        only_key: Option<&PinnedKey>,
        after_material_open: impl Fn(&Path),
    ) -> Result<Self, DureBackendTransportError> {
        if let Some(address) = selected.profile.transport.local_address() {
            return connect_local(address, deadline).await.map(Self::Local);
        }
        match &selected.profile.transport {
            ProfileTransport::Ssh { endpoint, .. } => {
                let (mut child, materials) = spawn_ssh(
                    selected,
                    config,
                    deadline,
                    only_key,
                    after_material_open,
                    ssh_arguments,
                )
                .await?;
                let stdin = child.process.stdin.take().ok_or_else(|| {
                    DureBackendTransportError::new(
                        "backend_transport_ssh_unavailable",
                        "the SSH backend input stream is unavailable",
                    )
                })?;
                let stdout = child.process.stdout.take().ok_or_else(|| {
                    DureBackendTransportError::new(
                        "backend_transport_ssh_unavailable",
                        "the SSH backend output stream is unavailable",
                    )
                })?;
                #[cfg(all(test, unix))]
                let stdin = Box::new(stdin);
                Ok(Self::Ssh {
                    child,
                    stdin,
                    stdout: BufReader::new(stdout),
                    materials: Some(materials),
                    gateway: matches!(endpoint, ProfileEndpoint::UnixSocket { .. }),
                })
            }
            _ => Err(DureBackendTransportError::new(
                "backend_transport_endpoint_unsupported",
                "the selected backend endpoint is unsupported",
            )),
        }
    }

    pub async fn exchange(
        &mut self,
        mut request: &[u8],
        deadline: Instant,
    ) -> Result<Vec<u8>, DureBackendTransportError> {
        let exchanged = async {
            self.write_frame(&mut request).await?;
            self.read_frame().await
        };
        timeout_at(deadline, exchanged)
            .await
            .unwrap_or_else(|_| {
                Err(DureBackendTransportError::new(
                    "backend_transport_timeout",
                    "the backend request exceeded its deadline",
                ))
            })
            .map_err(|mut error| {
                error.incomplete_ssh_write =
                    matches!(self, Self::Ssh { .. }) && !request.is_empty();
                error
            })
    }

    pub async fn write_request(
        &mut self,
        mut request: &[u8],
    ) -> Result<(), DureBackendTransportError> {
        self.write_frame(&mut request).await
    }

    /// Advance the slice as bytes go out. Once it is empty the server may
    /// have received the whole line, even if flushing or reading fails.
    async fn write_frame(&mut self, request: &mut &[u8]) -> Result<(), DureBackendTransportError> {
        match self {
            Self::Local(reader) => {
                reader.get_mut().write_all_buf(request).await.map_err(|_| {
                    DureBackendTransportError::new(
                        "backend_transport_unavailable",
                        "the local backend request could not be written",
                    )
                })?;
                reader.get_mut().flush().await.map_err(|_| {
                    DureBackendTransportError::new(
                        "backend_transport_unavailable",
                        "the local backend request could not be flushed",
                    )
                })
            }
            Self::Ssh {
                child,
                stdin,
                gateway,
                materials,
                ..
            } => {
                let materials = materials.as_ref();
                if has_ended(child)? {
                    return Err(ssh_ended(
                        child,
                        *gateway,
                        materials,
                        "the SSH backend process exited",
                    )
                    .await);
                }
                // A child that ends while the request goes out may say why.
                if stdin.write_all_buf(request).await.is_err() {
                    return Err(ssh_ended(
                        child,
                        *gateway,
                        materials,
                        "the SSH backend request could not be written",
                    )
                    .await);
                }
                if stdin.flush().await.is_err() {
                    return Err(ssh_ended(
                        child,
                        *gateway,
                        materials,
                        "the SSH backend request could not be flushed",
                    )
                    .await);
                }
                Ok(())
            }
        }
    }

    pub async fn read_frame(&mut self) -> Result<Vec<u8>, DureBackendTransportError> {
        match self {
            Self::Local(reader) => read_bounded_line(reader).await,
            Self::Ssh {
                child,
                stdin: _,
                stdout,
                gateway,
                materials,
            } => {
                let materials = materials.as_ref();
                // A complete reply can still be in the pipe after ssh exits.
                // Consult its status only if the read ends without a frame.
                match read_bounded_line(stdout).await {
                    Err(error)
                        if matches!(
                            error.code.as_str(),
                            "backend_transport_eof" | "backend_transport_unavailable"
                        ) =>
                    {
                        Err(ssh_ended(
                            child,
                            *gateway,
                            materials,
                            "the SSH backend connection ended unexpectedly",
                        )
                        .await)
                    }
                    read => read,
                }
            }
        }
    }

    /// [`Self::read_frame`], telling the server at each tick of `alive` that
    /// this side is still there. Only the wait for a frame's first bytes is
    /// broken off by a tick, so none is lost. A backend on this computer sees
    /// its connection close and is told nothing.
    pub async fn read_frame_saying_alive(
        &mut self,
        alive: &mut tokio::time::Interval,
    ) -> Result<Vec<u8>, DureBackendTransportError> {
        let Self::Ssh { stdin, stdout, .. } = self else {
            return self.read_frame().await;
        };
        loop {
            tokio::select! {
                _ = stdout.fill_buf() => break,
                _ = alive.tick() => {
                    // A link that is gone says so to the read.
                    let _ = stdin.write_all(b"\n").await;
                    let _ = stdin.flush().await;
                }
            }
        }
        self.read_frame().await
    }

    pub fn release_startup_materials(&mut self) {
        if let Self::Ssh { materials, .. } = self {
            drop(materials.take());
        }
    }

    pub async fn close(self) {
        self.close_with_material_hook(|| {}).await;
    }

    pub(crate) async fn close_with_material_hook(self, before_material_drop: impl FnOnce()) {
        if let Self::Ssh {
            mut child,
            stdin,
            materials,
            ..
        } = self
        {
            drop(stdin);
            let _ = child.process.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(1), child.process.wait()).await;
            drop(child);
            before_material_drop();
            drop(materials);
        }
    }
}
