use crate::ClientError;
use hmux_runtime_contract::{read_json_frame, write_json_frame};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_STDERR_BYTES: usize = 256 * 1024;
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// On Windows, gives the child `command` starts no console window; elsewhere
/// it changes nothing. The runtime is a console program: started by the app,
/// which has no console, it would get a console window of its own, which
/// comes to the front and takes the keys each time one starts (#3742). The
/// child still has a console, without a window, and what it starts shares it.
/// Every child this crate starts talks over pipes, so none needs a window.
pub(crate) fn without_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    command
}

pub(crate) struct RuntimeBroker<Response> {
    label: &'static str,
    error_code: &'static str,
    child: Option<Child>,
    input: Option<ChildStdin>,
    response_receiver:
        Option<mpsc::Receiver<Result<Response, hmux_runtime_contract::RuntimeContractError>>>,
    response_reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<Result<Vec<u8>, std::io::Error>>>,
}

impl<Response> RuntimeBroker<Response>
where
    Response: DeserializeOwned + Send + 'static,
{
    pub(crate) fn spawn(
        command: &mut Command,
        label: &'static str,
        error_code: &'static str,
    ) -> Result<Self, ClientError> {
        // The Hosts this runtime starts run the person's agents and shells.
        #[cfg(unix)]
        hebbian_bounded_process::person_launch::restore(command);
        #[cfg(windows)]
        command.envs(hebbian_bounded_process::person_launch::path_override());
        let mut child = without_console_window(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                runtime_error(
                    error_code,
                    format!("could not start {label} runtime: {error}"),
                )
            })?;
        let input = child.stdin.take().ok_or_else(|| {
            runtime_error(error_code, format!("{label} runtime stdin is unavailable"))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            runtime_error(error_code, format!("{label} runtime stdout is unavailable"))
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            runtime_error(error_code, format!("{label} runtime stderr is unavailable"))
        })?;
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let response_reader = thread::spawn(move || {
            let mut stdout = stdout;
            let _ = response_tx.send(read_json_frame::<Response>(&mut stdout));
        });
        let stderr_reader = thread::spawn(move || read_bounded(stderr, MAX_STDERR_BYTES));
        Ok(Self {
            label,
            error_code,
            child: Some(child),
            input: Some(input),
            response_receiver: Some(response_rx),
            response_reader: Some(response_reader),
            stderr_reader: Some(stderr_reader),
        })
    }

    pub(crate) fn write(&mut self, value: &impl Serialize) -> Result<(), ClientError> {
        let input = self.input.as_mut().ok_or_else(|| {
            runtime_error(
                self.error_code,
                format!("{} runtime stdin is closed", self.label),
            )
        })?;
        write_json_frame(input, value).map_err(|error| {
            runtime_error(
                self.error_code,
                format!("could not write {} request: {error}", self.label),
            )
        })
    }

    /// Serializes `value`, writes it to stdin, and closes stdin before
    /// `deadline`. If the child stalls without draining stdin (for example on
    /// a 16 KiB macOS pipe buffer), kills and reaps the child before returning
    /// a timeout error so the write thread unblocks cleanly.
    pub(crate) fn write_and_close_before(
        &mut self,
        value: &impl Serialize,
        deadline: Instant,
    ) -> Result<(), ClientError> {
        let mut frame = Vec::new();
        write_json_frame(&mut frame, value).map_err(|error| {
            runtime_error(
                self.error_code,
                format!("could not encode {} request: {error}", self.label),
            )
        })?;
        let mut input = self.input.take().ok_or_else(|| {
            runtime_error(
                self.error_code,
                format!("{} runtime stdin is closed", self.label),
            )
        })?;
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let writer = thread::spawn(move || {
            let result = input.write_all(&frame);
            drop(input);
            let _ = done_tx.send(result);
        });
        let remaining = deadline.saturating_duration_since(Instant::now());
        match done_rx.recv_timeout(remaining) {
            Ok(Ok(())) => {
                let _ = writer.join();
                Ok(())
            }
            Ok(Err(error)) => {
                let _ = writer.join();
                Err(runtime_error(
                    self.error_code,
                    format!("could not write {} request: {error}", self.label),
                ))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let err = self.terminate_with_timeout(format!(
                    "{} runtime did not read its request before its deadline",
                    self.label
                ));
                let _ = writer.join();
                Err(err)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = writer.join();
                Err(runtime_error(
                    self.error_code,
                    format!("{} request writer panicked", self.label),
                ))
            }
        }
    }

    pub(crate) fn close_input(&mut self) {
        self.input.take();
    }

    pub(crate) fn read_response(&mut self) -> Result<Response, ClientError> {
        self.read_response_with_deadline(None)
    }

    pub(crate) fn read_response_before(
        &mut self,
        deadline: Instant,
    ) -> Result<Response, ClientError> {
        self.read_response_with_deadline(Some(deadline))
    }

    fn read_response_with_deadline(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Response, ClientError> {
        // The runtime owns operation-specific deadlines when no caller deadline
        // is given. When a caller deadline is given, kill and reap the child
        // before returning so an expired call never orphans the runtime.
        let receiver = self
            .response_receiver
            .take()
            .expect("runtime broker response is read exactly once");
        let received = match deadline {
            Some(limit) => {
                match receiver.recv_timeout(limit.saturating_duration_since(Instant::now())) {
                    Ok(decoded) => Ok(decoded),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return Err(self.terminate_with_timeout(format!(
                            "{} runtime did not answer before its deadline",
                            self.label
                        )));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => Err(runtime_error(
                        self.error_code,
                        format!("{} response reader panicked", self.label),
                    )),
                }
            }
            None => receiver.recv().map_err(|_| {
                runtime_error(
                    self.error_code,
                    format!("{} response reader panicked", self.label),
                )
            }),
        };
        if let Some(reader) = self.response_reader.take() {
            let _ = reader.join();
        }
        let response = received.and_then(|decoded| {
            decoded.map_err(|error| {
                runtime_error(
                    self.error_code,
                    format!("could not decode {} response: {error}", self.label),
                )
            })
        });
        if response.is_ok() {
            return response;
        }
        match self.wait_for_exit(deadline) {
            Ok(Some(status)) => {
                self.child.take();
                if !status.success() {
                    Err(self.exit_error(status))
                } else {
                    response
                }
            }
            Ok(None) => Err(self.terminate_with_timeout(format!(
                "{} runtime did not exit before its deadline",
                self.label
            ))),
            Err(error) => Err(self.terminate_with_message(format!(
                "could not wait for {} runtime: {error}",
                self.label
            ))),
        }
    }

    pub(crate) fn finish(self) -> Result<(), ClientError> {
        self.finish_with_deadline(None)
    }

    pub(crate) fn finish_before(self, deadline: Instant) -> Result<(), ClientError> {
        self.finish_with_deadline(Some(deadline))
    }

    fn finish_with_deadline(mut self, deadline: Option<Instant>) -> Result<(), ClientError> {
        self.close_input();
        let status = match self.wait_for_exit(deadline) {
            Ok(Some(status)) => status,
            Ok(None) => {
                return Err(self.terminate_with_timeout(format!(
                    "{} runtime did not finalize before its deadline",
                    self.label
                )));
            }
            Err(error) => {
                return Err(self.terminate_with_message(format!(
                    "could not wait for {} runtime finalization: {error}",
                    self.label
                )));
            }
        };
        self.child.take();
        if let Some(reader) = self.response_reader.take() {
            let _ = reader.join();
        }
        if status.success() {
            self.join_stderr().map(|_| ()).map_err(|error| {
                runtime_error(
                    self.error_code,
                    format!("could not read {} runtime stderr: {error}", self.label),
                )
            })
        } else {
            Err(self.exit_error(status))
        }
    }

    fn wait_for_exit(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<ExitStatus>, std::io::Error> {
        let Some(limit) = deadline else {
            return self.child_mut().wait().map(Some);
        };
        loop {
            if let Some(status) = self.child_mut().try_wait()? {
                return Ok(Some(status));
            }
            let remaining = limit.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            thread::sleep(remaining.min(EXIT_POLL_INTERVAL));
        }
    }

    fn child_mut(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("runtime broker child is available until finalization")
    }

    fn exit_error(&mut self, status: ExitStatus) -> ClientError {
        let stderr = self
            .join_stderr()
            .unwrap_or_else(|error| format!("could not read runtime stderr: {error}").into_bytes());
        runtime_error(
            self.error_code,
            format!(
                "{} runtime exited with {status}: {}",
                self.label,
                String::from_utf8_lossy(&stderr).trim()
            ),
        )
    }

    fn join_stderr(&mut self) -> Result<Vec<u8>, std::io::Error> {
        self.stderr_reader
            .take()
            .map(|reader| {
                reader
                    .join()
                    .map_err(|_| std::io::Error::other("runtime stderr reader panicked"))?
            })
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    fn terminate_and_collect_detail(&mut self, message: String) -> String {
        self.close_input();
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.child.take();
        if let Some(reader) = self.response_reader.take() {
            let _ = reader.join();
        }
        let stderr = self.join_stderr().unwrap_or_default();
        let detail = String::from_utf8_lossy(&stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            message
        } else {
            format!("{message}: {detail}")
        }
    }

    fn terminate_with_message(&mut self, message: String) -> ClientError {
        let detail = self.terminate_and_collect_detail(message);
        runtime_error(self.error_code, detail)
    }

    fn terminate_with_timeout(&mut self, message: String) -> ClientError {
        let detail = self.terminate_and_collect_detail(message);
        ClientError::Io {
            operation: "runtime broker",
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, detail),
        }
    }
}

impl<Response> Drop for RuntimeBroker<Response> {
    fn drop(&mut self) {
        self.input.take();
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.child.take();
        if let Some(reader) = self.response_reader.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_bounded(mut reader: impl Read, maximum: usize) -> Result<Vec<u8>, std::io::Error> {
    let mut retained = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(retained);
        }
        let remaining = maximum.saturating_sub(retained.len());
        retained.extend_from_slice(&buffer[..count.min(remaining)]);
    }
}

fn runtime_error(code: &'static str, message: impl Into<String>) -> ClientError {
    ClientError::transport(code, message)
}
