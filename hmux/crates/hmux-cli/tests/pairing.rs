//! Drives the real `hmux pair` binary with a stand-in phone.
//!
//! The subprocess and the socket are the point. The in-crate tests exercise the
//! decision function; this exercises the thing an actual phone will meet — the
//! QR payload it has to parse, the TCP port it has to reach, the proof it has
//! to compute, and the `authorized_keys` files that must still be correct
//! afterwards on two different machines.
//!
//! The HMAC here is written from RFC 2104 rather than imported from the crate
//! under test. A stand-in client that borrows the implementation it is meant to
//! check would agree with a wrong one; the phone half will be written from the
//! specification, so the stand-in is too.
//!
//! Against unmodified `main` every test here fails at spawn: `pair` is not a
//! subcommand, so clap exits 2 and no payload is ever printed.
#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;
#[path = "pairing/record.rs"]
mod record;

use base64::Engine as _;
use fixture_executable::write_fixture_executable;
use russh::keys::{Algorithm, PrivateKey};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: u32 = 1;
const REMOTE_WIRE_PUBLIC_KEY_SEED: u8 = 6;

fn hmux() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hmux"))
}

/// HMAC-SHA256, written from RFC 2104 so the stand-in checks rather than echoes.
fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner: Vec<u8> = block.iter().map(|byte| byte ^ 0x36).collect();
    let outer: Vec<u8> = block.iter().map(|byte| byte ^ 0x5c).collect();
    let mut first = Sha256::new();
    first.update(&inner);
    first.update(message);
    let first = first.finalize();
    let mut second = Sha256::new();
    second.update(&outer);
    second.update(first);
    second.finalize().to_vec()
}

/// Length-prefixed transcript, as documented in `pairing::token`.
fn transcript(label: &[u8], fields: &[&[u8]]) -> Vec<u8> {
    let mut encoded = Vec::new();
    for field in std::iter::once(&label).chain(fields.iter()) {
        encoded.extend_from_slice(&(field.len() as u64).to_be_bytes());
        encoded.extend_from_slice(field);
    }
    encoded
}

fn sample_public_key(seed: u8) -> String {
    let mut blob = Vec::new();
    blob.extend_from_slice(&(b"ssh-ed25519".len() as u32).to_be_bytes());
    blob.extend_from_slice(b"ssh-ed25519");
    blob.extend_from_slice(&32u32.to_be_bytes());
    blob.extend_from_slice(&[seed; 32]);
    format!(
        "ssh-ed25519 {} kattpish@phone",
        base64::engine::general_purpose::STANDARD.encode(&blob)
    )
}

fn fingerprint_of(public_key: &str) -> String {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(public_key.split_whitespace().nth(1).unwrap())
        .unwrap();
    format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(blob))
    )
}

struct Fixture {
    root: tempfile::TempDir,
    laptop_ssh_port: u16,
    host_key_server: Mutex<Option<JoinHandle<()>>>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_local_sshd(true)
    }

    fn remote_only() -> Self {
        Self::with_local_sshd(false)
    }

    fn with_local_sshd(start_sshd: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let public_key = host_key.public_key().to_openssh().unwrap();
        let (laptop_ssh_port, host_key_server) = if start_sshd {
            let (port, server) = start_host_key_server(host_key);
            (port, Some(server))
        } else {
            (0, None)
        };
        let fixture = Self {
            root,
            laptop_ssh_port,
            host_key_server: Mutex::new(host_key_server),
        };
        std::fs::create_dir_all(fixture.laptop_home().join(".ssh")).unwrap();
        std::fs::create_dir_all(fixture.remote_home().join(".ssh")).unwrap();
        std::fs::write(fixture.host_key(), format!("{public_key}\n")).unwrap();
        std::fs::write(
            fixture.inventory(),
            r#"{"version":3,"agents":[],"projects":[],"sshHosts":[
                {"id":"build","name":"build box","host":"build.example","port":22,
                 "user":"kattpish","auth":"auto"},
                {"id":"archive","name":"cold archive","host":"unreachable.example","port":22,
                 "user":"kattpish","auth":"auto"}]}"#,
        )
        .unwrap();
        // The remote's key, trusted under both names, as `ssh -G` names the
        // file for the stub.
        let remote_key = sample_public_key(REMOTE_WIRE_PUBLIC_KEY_SEED);
        let remote_key = remote_key.rsplit_once(' ').unwrap().0;
        std::fs::write(
            fixture.known_hosts(),
            format!("build.example {remote_key}\nunreachable.example {remote_key}\n"),
        )
        .unwrap();
        fixture.write_ssh_stub();
        fixture
    }

    fn recorded_hosts(&self) -> serde_json::Value {
        let registry: serde_json::Value = serde_json::from_slice(&read(&self.devices())).unwrap();
        registry["devices"][0]["hosts"].clone()
    }

    fn known_hosts(&self) -> PathBuf {
        self.path("known_hosts")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn laptop_home(&self) -> PathBuf {
        self.path("laptop-home")
    }

    fn remote_home(&self) -> PathBuf {
        self.path("remote-home")
    }

    fn host_key(&self) -> PathBuf {
        self.path("ssh_host_ed25519_key.pub")
    }

    fn inventory(&self) -> PathBuf {
        self.path("agents.json")
    }

    fn devices(&self) -> PathBuf {
        self.path("paired-devices.json")
    }

    fn laptop_authorized_keys(&self) -> PathBuf {
        self.laptop_home().join(".ssh/authorized_keys")
    }

    fn remote_authorized_keys(&self) -> PathBuf {
        self.remote_home().join(".ssh/authorized_keys")
    }

    fn remote_wire_fingerprint(&self) -> String {
        fingerprint_of(&sample_public_key(REMOTE_WIRE_PUBLIC_KEY_SEED))
    }

    /// Stands in for `ssh`: reachable for `build.example`, timed out for
    /// `unreachable.example`, and it prints a login banner first so the receipt
    /// parser is exercised the way a real login shell exercises it. Asked with
    /// `-G`, it names the fixture's known_hosts file. Like `ssh`, it goes on
    /// only when the known_hosts file it is given holds the remote's key.
    fn write_ssh_stub(&self) {
        let stub = self.path("ssh-stub.sh");
        write_fixture_executable(
            &stub,
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_SSH_LOG"
destination=""
mode=""
debug_log=""
identity_file=""
previous=""
for argument in "$@"; do
  if [ "$previous" = "-E" ]; then
    debug_log="$argument"
  fi
  if [ "$previous" = "-i" ]; then
    identity_file="$argument"
  fi
  case "$argument" in
    jump-a|jump-copy) destination="kattpish@build.example" ;;
    jump-b)
      if [ "$FAKE_SECOND_OFFLINE" = yes ]; then
        echo "ssh: connection timed out" >&2
        exit 255
      fi
      destination="kattpish@build.example"
      FAKE_REMOTE_HOME="$FAKE_REMOTE_HOME-b"
      FAKE_KNOWN_HOSTS="$FAKE_KNOWN_HOSTS-b"
      FAKE_REMOTE_KEY="$FAKE_SECOND_KEY"
      FAKE_REMOTE_HOST_KEY_FINGERPRINT="$FAKE_SECOND_PIN"
      ;;
    *@*) destination="$argument" ;;
    *capabilities*) mode="capabilities" ;;
    *apply-authorized-key*) mode="apply-authorized-key" ;;
    *remove-authorized-key*) mode="remove-authorized-key" ;;
  esac
  previous="$argument"
done
known_hosts=""
for argument in "$@"; do
  case "$argument" in UserKnownHostsFile=*) known_hosts="${argument#UserKnownHostsFile=}" ;; esac
done
known_hosts="${known_hosts#\"}"
known_hosts="${known_hosts%\"}"
if [ "$1" = "-G" ]; then
  printf 'user %s\nhostname %s\nport 22\nuserknownhostsfile %s\nglobalknownhostsfile none\n' \
    "${destination%@*}" "${destination#*@}" "$FAKE_KNOWN_HOSTS"
  exit 0
fi
if [ -n "$FAKE_EXPECT_IDENTITY_FILE" ] && [ "$mode" = "remove-authorized-key" ] && [ "$identity_file" != "$FAKE_EXPECT_IDENTITY_FILE" ]; then
  echo "Load key $identity_file: Operation not permitted" >&2
  exit 255
fi
case "$destination" in
  *@unreachable.example)
    echo "ssh: connect to host unreachable.example port 22: Operation timed out" >&2
    exit 255
    ;;
esac
if [ "$FAKE_CHANGED" = yes ]; then
  printf 'debug1: Server host key: ssh-ed25519 SHA256:changed\nHost key verification failed.\n' >> "$debug_log"
  exit 255
fi
if [ -n "$known_hosts" ] && ! grep -q " $FAKE_REMOTE_KEY\$" "$known_hosts"; then
  printf 'debug1: Server host key: ssh-ed25519 %s\nHost key verification failed.\n' \
    "$FAKE_REMOTE_HOST_KEY_FINGERPRINT" >> "$debug_log"
  exit 255
fi
if [ -n "$debug_log" ]; then
  printf 'debug1: Server host key: ssh-ed25519 %s\nAuthenticated to build.example using publickey.\ndebug1: Sending command: hmux pair %s\n' \
    "$FAKE_REMOTE_HOST_KEY_FINGERPRINT" "$mode" >> "$debug_log"
fi
case "$destination" in
  *@dropped.example)
    cat >/dev/null
    echo "Connection closed by dropped.example" >&2
    exit 255
    ;;
esac
echo "Welcome to build.example"
export HOME="$FAKE_REMOTE_HOME"
if [ "$mode" = capabilities ]; then
  if [ "$FAKE_ACCESS_V1" = yes ]; then echo pairing_access_v1; exit 0; fi
  if [ "$FAKE_OLDER" = yes ]; then echo pairing_v1; exit 0; fi
  exec "$HMUX_UNDER_TEST" capabilities
fi
if [ "$FAKE_OFFLINE_AFTER_PROBE" = yes ]; then
  echo "ssh: connection timed out" >&2
  exit 255
fi
if [ "$FAKE_SPURIOUS_CONNECTION" = yes ]; then
  "$HMUX_UNDER_TEST" pair "$mode" | sed 's/"already_present":true/"already_present":true,"connections":"pending"/'
  exit $?
fi
if [ "$FAKE_PENDING_CONNECTION" = yes ]; then
  "$HMUX_UNDER_TEST" pair "$mode" | sed 's/"connections":"[a-z_]*"/"connections":"pending"/'
  exit $?
fi
if [ "$FAKE_ACCESS_V1" = yes ]; then
  tee "$HOME/request.json" | "$HMUX_UNDER_TEST" pair "$mode"
  exit $?
fi
if [ -n "$FAKE_WAIT_FOR_RELEASE" ]; then
  receipt=$("$HMUX_UNDER_TEST" pair "$mode") || exit 1
  until [ -f "$FAKE_WAIT_FOR_RELEASE" ]; do sleep 0.02; done
  echo "$receipt"
  exit 0
fi
if [ "$FAKE_STALE_RECEIPT" = yes ]; then
  cat >/dev/null
  echo '{"version":1,"installed":true,"already_present":false,"authorized_keys_path":"old"}'
  exit 0
fi
if [ "$FAKE_DROP_REPLY" = yes ]; then
  "$HMUX_UNDER_TEST" pair "$mode" >/dev/null
  exit 255
fi
if [ "$FAKE_OLDER" = yes ]; then
  tee "$HOME/legacy-request.json" | "$HMUX_UNDER_TEST" pair "$mode" | sed 's/,"connections":"[a-z_]*"//'
  exit $?
fi
exec "$HMUX_UNDER_TEST" pair "$mode"
"#,
        );
    }

    fn command(&self) -> Command {
        let mut command = Command::new(hmux());
        command
            .env("HOME", self.laptop_home())
            .env("HMUX_PAIRING_INVENTORY", self.inventory())
            .env("HMUX_PAIRING_DEVICES", self.devices())
            .env("HMUX_PAIRING_SSH", self.path("ssh-stub.sh"))
            .env("FAKE_SSH_LOG", self.path("ssh.log"))
            .env("FAKE_REMOTE_HOME", self.remote_home())
            .env(
                "FAKE_SECOND_KEY",
                sample_public_key(7).split_whitespace().nth(1).unwrap(),
            )
            .env("FAKE_SECOND_PIN", fingerprint_of(&sample_public_key(7)))
            .env("FAKE_KNOWN_HOSTS", self.known_hosts())
            .env(
                "FAKE_REMOTE_KEY",
                sample_public_key(REMOTE_WIRE_PUBLIC_KEY_SEED)
                    .split_whitespace()
                    .nth(1)
                    .unwrap(),
            )
            .env(
                "FAKE_REMOTE_HOST_KEY_FINGERPRINT",
                self.remote_wire_fingerprint(),
            )
            .env("HMUX_UNDER_TEST", hmux());
        command
    }

    fn key_request(&self, verb: &str, request: &str) -> std::process::Output {
        let mut child = self
            .command()
            .env("HOME", self.remote_home())
            .args(["pair", verb])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn with_routes(second: &str) -> Self {
        let f = Self::remote_only();
        std::fs::create_dir_all(f.path("remote-home-b/.ssh")).unwrap();
        std::fs::write(
            f.path("known_hosts-b"),
            format!("build.example {}\n", sample_public_key(7)),
        )
        .unwrap();
        let mut inventory: serde_json::Value =
            serde_json::from_slice(&read(&f.inventory())).unwrap();
        inventory["sshHosts"][0]["sshConfigAlias"] = serde_json::json!("jump-a");
        inventory["sshHosts"][1] = inventory["sshHosts"][0].clone();
        inventory["sshHosts"][1]["id"] = serde_json::json!("other");
        inventory["sshHosts"][1]["sshConfigAlias"] = serde_json::json!(second);
        std::fs::write(f.inventory(), inventory.to_string()).unwrap();
        f
    }

    fn pair_phone(&self, id: &str, hosts: &[&str]) {
        let mut args = vec!["--remote-only", "--device-id", id, "--host-ids"];
        args.extend_from_slice(hosts);
        let pairing = self.start_pairing_with(&args);
        let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
        assert_eq!(answer["device_id"], id);
        assert!(pairing.finish().0);
    }

    fn pair_build(&self, id: &str, flags: &[&str]) -> serde_json::Value {
        let mut args = vec!["--remote-only", "--device-id", id, "--host-ids", "build"];
        args.extend_from_slice(flags);
        let pairing = self.start_pairing_with(&args);
        let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
        let (success, report, _) = pairing.finish();
        assert!(success);
        if answer["hosts"][0]["failure"] == "unmanaged" {
            assert!(
                report.contains("Unmanaged") && !report.contains("FAILED"),
                "{report}"
            );
        }
        assert_eq!(answer["hosts"][0]["installed"], true);
        answer["hosts"][0].clone()
    }

    fn typing_gateway(&self) -> Child {
        let gateway = self
            .command()
            .env("HOME", self.remote_home())
            .args(["mobile-gateway", "--role", "controller"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let lock = self.remote_home().join(".hmux/gateways-0");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::File::open(&lock)
            .is_ok_and(|file| fs2::FileExt::try_lock_exclusive(&file).is_err())
        {
            assert!(
                Instant::now() < deadline,
                "the typing gateway did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        gateway
    }

    fn pair_watch_with_lost_reply(&self) {
        let pairing = self.start_pairing_command(
            self.command().env("FAKE_DROP_REPLY", "yes"),
            &[
                "--remote-only",
                "--device-id",
                "watch",
                "--host-ids",
                "build",
            ],
        );
        let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
        assert_eq!(answer["hosts"][0]["installed"], false);
        assert!(answer["hosts"][0]["failure"].is_string());
        assert!(pairing.finish().0);
        let line = std::fs::read_to_string(self.remote_authorized_keys()).unwrap();
        assert!(line.contains("hmux-pairing:watch") && !line.contains("--role controller"));
    }

    fn withdraw(&self, id: &str) {
        let result = self
            .command()
            .args(["pair", "revoke", id, "--json"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["hosts"][0]["removed"], false);
        assert!(report["hosts"][0]["failure"].is_null());
    }

    fn access(&self) -> serde_json::Value {
        let result = self
            .command()
            .args(["pair", "access", "--json"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn switch(&self, host: &str, state: &str, fault: &str) -> serde_json::Value {
        let result = self
            .command()
            .args([
                "pair",
                "set-access",
                "--device-id=phone",
                "--host-id",
                host,
                "--set",
                state,
                "--json",
            ])
            .env(fault, "yes")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()["outcome"].clone()
    }

    fn start_pairing(&self) -> PairingProcess {
        self.start_pairing_with(&[])
    }

    fn start_pairing_with(&self, extra_args: &[&str]) -> PairingProcess {
        self.start_pairing_command(&mut self.command(), extra_args)
    }

    fn start_pairing_command(&self, command: &mut Command, extra_args: &[&str]) -> PairingProcess {
        let mut child = command
            .args([
                "pair",
                "start",
                "--address",
                "127.0.0.1",
                "--print-payload",
                "--port",
                "0",
                "--ttl-seconds",
                "30",
                "--host-key",
            ])
            .arg(self.host_key())
            .arg("--laptop-ssh-port")
            .arg(self.laptop_ssh_port.to_string())
            .args(extra_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut payload = None;
        let mut line = String::new();
        while stdout.read_line(&mut line).unwrap() > 0 {
            if let Some(rest) = line.trim_end().strip_prefix("payload: ") {
                payload = Some(rest.to_string());
                break;
            }
            line.clear();
        }
        if let Some(server) = self.host_key_server.lock().unwrap().take() {
            server
                .join()
                .expect("the host-key server completed its handshake");
        }
        PairingProcess {
            child,
            stdout,
            payload: payload.expect("`hmux pair start` must print its payload"),
        }
    }
}

#[test]
fn remote_only_pairing_keeps_remote_hosts_and_omits_this_laptop() {
    let fixture = Fixture::remote_only();
    let pairing = fixture.start_pairing_with(&["--remote-only"]);
    let answer = pairing.request(&pairing.signed_request("kattpish phone", &sample_public_key(9)));

    let hosts = answer["hosts"].as_array().unwrap();
    let ids: Vec<&str> = hosts
        .iter()
        .filter_map(|host| host["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["build", "archive"]);
    assert!(!fixture.laptop_authorized_keys().exists());

    let (success, report, stderr) = pairing.finish();
    assert!(success, "{stderr}");
    assert!(report.starts_with(&format!(
        "Paired: {}\n",
        answer["device_id"].as_str().unwrap()
    )));
    assert!(report.contains("  Installed  build box (kattpish@build.example:22)"));
    assert!(report.contains("  FAILED     cold archive (kattpish@unreachable.example:22)"));
    assert!(report.contains("1 server(s) did not receive the key."));
}

#[test]
fn only_selected_servers_are_asked_even_for_ssh_configuration() {
    let fixture = Fixture::remote_only();
    let pairing = fixture.start_pairing_with(&["--remote-only", "--host-ids", "build"]);
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
    let (success, report, stderr) = pairing.finish();
    assert!(success, "{stderr}");
    assert_eq!(answer["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(answer["hosts"][0]["id"], "build");
    assert_eq!(answer["hosts"][0]["installed"], true);
    let recorded = fixture.recorded_hosts();
    assert_eq!(recorded.as_array().unwrap().len(), 1);
    assert_eq!(recorded[0]["id"], "build");
    assert!(!report.contains("cold archive"));
    let calls = std::fs::read_to_string(fixture.path("ssh.log")).unwrap();
    assert!(calls.contains("-G ") && calls.contains("apply-authorized-key"));
    assert!(!calls.contains("unreachable.example"), "{calls}");
}

#[test]
fn an_empty_selection_pairs_through_the_hub_without_contacting_any_server() {
    let fixture = Fixture::remote_only();
    let pairing = fixture.start_pairing_with(&["--remote-only", "--host-ids"]);
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
    let (success, _, stderr) = pairing.finish();
    assert!(success, "{stderr}");
    assert_eq!(answer["status"], "paired");
    assert_eq!(answer["hosts"], serde_json::json!([]));
    assert_eq!(fixture.recorded_hosts(), serde_json::json!([]));
    assert!(!fixture.path("ssh.log").exists());
    assert!(!fixture.laptop_authorized_keys().exists());
    assert!(!fixture.remote_authorized_keys().exists());
}

#[test]
fn an_empty_selection_keeps_local_ssh_unless_remote_only() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing_with(&["--host-ids"]);
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
    let (success, _, stderr) = pairing.finish();
    assert!(success, "{stderr}");
    assert_eq!(answer["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(answer["hosts"][0]["id"], "this-laptop");
    assert_eq!(answer["hosts"][0]["installed"], true);
    assert!(fixture.laptop_authorized_keys().exists());
    assert!(!fixture.path("ssh.log").exists());
}

#[test]
fn offline_needs_a_selected_server_before_it_can_make_a_code() {
    let fixture = Fixture::remote_only();
    let output = fixture
        .command()
        .args(["pair", "offline", "--host-ids"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("select at least one SSH host"));
    assert!(output.stdout.is_empty());
    assert!(!fixture.devices().exists());
    assert!(!fixture.path("ssh.log").exists());
}

#[test]
fn an_unknown_host_is_refused_before_binding_or_writing() {
    let fixture = Fixture::remote_only();
    // An attempted bind would report a port conflict instead of the missing host.
    let occupied = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = occupied.local_addr().unwrap().port().to_string();
    for mode in ["start", "offline"] {
        let mut command = fixture.command();
        command.args(["pair", mode, "--host-ids", "build", "missing"]);
        if mode == "start" {
            command.args(["--port", &port]);
        }
        let output = command.output().unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success());
        assert!(error.contains("unknown SSH host ID 'missing'"), "{error}");
        assert!(output.stdout.is_empty());
        assert!(!fixture.path("ssh.log").exists());
        assert!(!fixture.devices().exists());
        assert!(!fixture.laptop_authorized_keys().exists());
        assert!(!fixture.remote_authorized_keys().exists());
    }
}

#[test]
fn losing_a_selected_server_after_sending_the_key_does_not_stop_the_next_one() {
    let fixture = Fixture::remote_only();
    let inventory = std::fs::read_to_string(fixture.inventory()).unwrap();
    std::fs::write(fixture.inventory(), inventory.replace(
        r#""sshHosts":["#,
        r#""sshHosts":[{"id":"lost","name":"Lab","host":"dropped.example","port":22,"user":"me"},"#,
    )).unwrap();
    let trust = std::fs::read_to_string(fixture.known_hosts()).unwrap();
    std::fs::write(
        fixture.known_hosts(),
        trust.replace("unreachable.example", "dropped.example"),
    )
    .unwrap();
    let pairing =
        fixture.start_pairing_with(&["--remote-only", "--host-ids=build", "--host-ids=lost"]);
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
    let (success, report, stderr) = pairing.finish();
    assert!(success, "{stderr}");
    assert_eq!(answer["hosts"].as_array().unwrap().len(), 2);
    assert_eq!(answer["hosts"][0]["id"], "lost");
    assert_eq!(answer["hosts"][0]["installed"], false);
    assert!(
        answer["hosts"][0]["failure"]
            .as_str()
            .unwrap()
            .contains("Connection closed")
    );
    assert_eq!(answer["hosts"][1]["id"], "build");
    assert_eq!(answer["hosts"][1]["installed"], true);
    assert!(report.contains("FAILED     Lab") && report.contains("Installed  build box"));
    let recorded = fixture.recorded_hosts();
    assert_eq!(
        recorded[0]["host_key_fingerprint"],
        fixture.remote_wire_fingerprint()
    );
    assert_eq!(recorded[1]["installed"], true);
}

#[test]
fn only_selected_rows_must_be_valid_and_omission_still_checks_every_row() {
    for (field, malformed) in [
        ("port", serde_json::json!("bad")),
        ("host", serde_json::json!("")),
        ("user", serde_json::Value::Null),
    ] {
        let fixture = Fixture::remote_only();
        let mut registry: serde_json::Value =
            serde_json::from_slice(&read(&fixture.inventory())).unwrap();
        registry["sshHosts"][1][field] = malformed;
        std::fs::write(fixture.inventory(), registry.to_string()).unwrap();
        for args in [&[][..], &["--host-ids", "archive"][..]] {
            let output = fixture
                .command()
                .args(["pair", "start", "--remote-only"])
                .args(args)
                .output()
                .unwrap();
            assert!(!output.status.success());
            assert!(output.stdout.is_empty());
            assert!(!fixture.path("ssh.log").exists());
        }
        let pairing = fixture.start_pairing_with(&["--remote-only", "--host-ids=build"]);
        let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
        assert_eq!(answer["hosts"][0]["id"], "build");
        assert!(pairing.finish().0);
    }
}

#[test]
fn offline_uses_the_same_selection() {
    let fixture = Fixture::remote_only();
    let output = fixture
        .command()
        .args(["pair", "offline", "--host-ids", "build", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["installed"], serde_json::json!(["build"]));
    assert_eq!(report["failed"], serde_json::json!([]));
    assert_eq!(fixture.recorded_hosts().as_array().unwrap().len(), 1);
    assert!(
        !std::fs::read_to_string(fixture.path("ssh.log"))
            .unwrap()
            .contains("unreachable.example")
    );
}

#[derive(Clone, Copy)]
struct HostKeyServer;

impl russh::server::Handler for HostKeyServer {
    type Error = russh::Error;
}

/// One real SSH handshake, owned by this fixture. Pairing must learn the key
/// from the endpoint it advertises instead of from a parallel test seam.
fn start_host_key_server(host_key: PrivateKey) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let server = thread::Builder::new()
        .name("pairing-host-key-server".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                tokio::time::timeout(Duration::from_secs(5), async move {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let (stream, _) = listener.accept().await.unwrap();
                    let config = Arc::new(russh::server::Config {
                        keys: vec![host_key],
                        ..russh::server::Config::default()
                    });
                    let session = russh::server::run_stream(config, stream, HostKeyServer)
                        .await
                        .unwrap();
                    let _ = session.await;
                })
                .await
                .expect("pairing reached the host-key endpoint before the fixture deadline");
            });
        })
        .unwrap();
    (port, server)
}

struct PairingProcess {
    child: Child,
    stdout: BufReader<std::process::ChildStdout>,
    payload: String,
}

impl PairingProcess {
    fn fields(&self) -> BTreeMap<String, String> {
        let query = self
            .payload
            .strip_prefix("hmux-pair:1?")
            .expect("the payload names its scheme and version");
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    fn token(&self) -> Vec<u8> {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&self.fields()["t"])
            .expect("the token is base64url")
    }

    fn endpoint(&self) -> (String, u16) {
        let fields = self.fields();
        (fields["a"].clone(), fields["p"].parse().unwrap())
    }

    /// Sends one request as the phone would and returns the parsed answer.
    fn request(&self, body: &[u8]) -> serde_json::Value {
        let (address, port) = self.endpoint();
        let mut stream = TcpStream::connect((address.as_str(), port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        stream.write_all(body).unwrap();
        stream.write_all(b"\n").unwrap();
        let mut answer = String::new();
        BufReader::new(&stream).read_line(&mut answer).unwrap();
        serde_json::from_str(answer.trim()).unwrap_or_else(|error| {
            panic!("the answer was not JSON ({error}): {answer}");
        })
    }

    fn signed_request(&self, device_name: &str, public_key: &str) -> Vec<u8> {
        let nonce = [3u8; 16];
        let proof = hmac_sha256(
            &self.token(),
            &transcript(
                b"hmux-pairing-request-v1",
                &[
                    PROTOCOL_VERSION.to_string().as_bytes(),
                    device_name.as_bytes(),
                    public_key.as_bytes(),
                    &nonce,
                ],
            ),
        );
        serde_json::to_vec(&serde_json::json!({
            "version": PROTOCOL_VERSION,
            "device_name": device_name,
            "public_key": public_key,
            "nonce": base64::engine::general_purpose::STANDARD.encode(nonce),
            "proof": base64::engine::general_purpose::STANDARD.encode(proof),
        }))
        .unwrap()
    }

    fn unsigned_request(&self, device_name: &str, public_key: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "version": PROTOCOL_VERSION,
            "device_name": device_name,
            "public_key": public_key,
            "nonce": base64::engine::general_purpose::STANDARD.encode([3u8; 16]),
            "proof": base64::engine::general_purpose::STANDARD.encode([0u8; 32]),
        }))
        .unwrap()
    }

    /// Waits for the pairing window to close and returns its remaining output.
    fn finish(mut self) -> (bool, String, String) {
        let mut remaining = String::new();
        self.stdout.read_to_string(&mut remaining).ok();
        let mut stderr = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .ok();
        let status = self.child.wait().unwrap();
        (status.success(), remaining, stderr)
    }

    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

#[test]
fn a_stand_in_phone_pairs_once_and_the_window_then_stops_accepting() {
    let fixture = Fixture::new();
    // A pre-existing key whose file has no trailing newline: the exact shape
    // that a naive append silently corrupts.
    let existing = b"ssh-ed25519 AAAAteammatekey teammate@laptop";
    std::fs::write(fixture.laptop_authorized_keys(), existing).unwrap();

    let pairing = fixture.start_pairing();
    let advertised_pin = pairing.fields()["f"].clone();
    std::fs::write(fixture.host_key(), format!("{}\n", sample_public_key(8))).unwrap();
    let answer = pairing.request(&pairing.signed_request("kattpish phone", &sample_public_key(1)));
    assert_eq!(answer["status"], "paired", "{answer}");

    // Every configured server is named, including the one that failed.
    let hosts = answer["hosts"].as_array().unwrap();
    let by_id: BTreeMap<&str, &serde_json::Value> = hosts
        .iter()
        .map(|host| (host["id"].as_str().unwrap(), host))
        .collect();
    assert_eq!(
        by_id.keys().copied().collect::<Vec<_>>(),
        vec!["archive", "build", "this-laptop"],
        "a host that failed must be named, not omitted: {answer}"
    );
    assert_eq!(by_id["this-laptop"]["installed"], true);
    assert_eq!(by_id["build"]["installed"], true);
    assert_eq!(by_id["archive"]["installed"], false);
    let remote_wire_fingerprint = fixture.remote_wire_fingerprint();
    assert_eq!(
        by_id["build"]["host_key_fingerprint"].as_str(),
        Some(remote_wire_fingerprint.as_str()),
        "the remote row must pin the key from its system-ssh connection"
    );
    assert!(
        by_id["archive"]["failure"]
            .as_str()
            .unwrap()
            .contains("unreachable.example"),
        "the failure must say which server and why: {answer}"
    );
    let stored_pin = by_id["this-laptop"]["host_key_fingerprint"]
        .as_str()
        .expect("this laptop stores the pin advertised in the QR")
        .strip_prefix("SHA256:")
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(stored_pin)
            .unwrap(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(advertised_pin)
            .unwrap(),
        "QR and receipt must remain projections of one observation after the source file changes"
    );

    // The teammate's key survived byte-for-byte, on its own line.
    let laptop = read(&fixture.laptop_authorized_keys());
    assert!(
        laptop.starts_with(existing),
        "the pre-existing bytes must be a prefix: {}",
        String::from_utf8_lossy(&laptop)
    );
    let laptop_text = String::from_utf8(laptop).unwrap();
    let mut lines = laptop_text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "ssh-ed25519 AAAAteammatekey teammate@laptop"
    );
    let installed = lines.next().expect("the new entry is its own line");
    let (options, _) = installed.split_once(" ssh-ed25519 ").unwrap();
    assert!(options.contains("command=\""), "{installed}");
    assert!(options.contains("restrict"), "{installed}");

    // The reachable server got the identical line, through the real ssh path.
    let remote = String::from_utf8(read(&fixture.remote_authorized_keys())).unwrap();
    assert_eq!(remote.lines().count(), 1);
    assert_eq!(remote.lines().next().unwrap(), installed);

    // Single use, observable from outside: the port is gone.
    let (address, port) = pairing.endpoint();
    let (success, report, _) = pairing.finish();
    assert!(success, "{report}");
    assert!(
        report.contains("cold archive"),
        "the report names the failure: {report}"
    );
    assert!(
        TcpStream::connect((address.as_str(), port)).is_err(),
        "a spent pairing window must stop accepting"
    );
}

#[test]
fn a_server_that_proves_no_key_known_hosts_holds_for_it_is_not_paired() {
    let fixture = Fixture::new();
    // known_hosts holds another key for both names than the one ssh reports.
    let other_key = sample_public_key(REMOTE_WIRE_PUBLIC_KEY_SEED + 1);
    let other_key = other_key.rsplit_once(' ').unwrap().0;
    std::fs::write(
        fixture.known_hosts(),
        format!("build.example {other_key}\nunreachable.example {other_key}\n"),
    )
    .unwrap();

    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("kattpish phone", &sample_public_key(1)));
    assert_eq!(answer["status"], "paired", "{answer}");
    let build = answer["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["id"] == "build")
        .unwrap();
    assert_eq!(build["installed"], false, "{answer}");
    assert_eq!(
        build["host_key_fingerprint"],
        serde_json::Value::Null,
        "{answer}"
    );
    let failure = build["failure"].as_str().unwrap();
    assert!(
        failure.starts_with(
            "build.example showed a different host key than the one on file. Ask whoever runs \
             the server whether it was changed. Only if they confirm it, remove the old key ("
        ) && failure.contains(&format!(
            "known_hosts, line 1) with `ssh-keygen -R build.example -f {}`, then connect once \
             with `ssh -F none -o StrictHostKeyChecking=ask",
            fixture.known_hosts().display()
        )) && failure.ends_with(
            "check and accept the new key. Removing a line forgets every server it names, and \
             each of the others is asked about again. Nothing was installed"
        ),
        "{failure}"
    );
    assert!(
        !String::from_utf8_lossy(&read(&fixture.remote_authorized_keys()))
            .contains("hmux-pairing:"),
        "nothing is installed on that server"
    );
    let registry: serde_json::Value = serde_json::from_slice(&read(&fixture.devices())).unwrap();
    let recorded = registry["devices"][0]["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["id"] == "build")
        .unwrap()
        .clone();
    assert_eq!(
        recorded["host_key_fingerprint"],
        serde_json::Value::Null,
        "{registry}"
    );
}

#[test]
fn a_request_without_the_token_installs_nothing_and_leaves_the_window_open() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing();

    let refusal = pairing.request(&pairing.unsigned_request("stranger", &sample_public_key(2)));
    assert_eq!(refusal["status"], "refused", "{refusal}");
    assert_eq!(refusal["reason"], "pairing_proof_rejected");
    assert!(
        read(&fixture.laptop_authorized_keys()).is_empty(),
        "an unproven request must install nothing on this laptop"
    );
    assert!(
        read(&fixture.remote_authorized_keys()).is_empty(),
        "an unproven request must install nothing on any server"
    );
    assert!(
        !fixture.devices().exists(),
        "an unproven request must not be recorded either"
    );

    // The owner's own scan still works: one junk packet must not burn the QR.
    let answer = pairing.request(&pairing.signed_request("kattpish phone", &sample_public_key(2)));
    assert_eq!(answer["status"], "paired", "{answer}");
    pairing.finish();
}

#[test]
fn a_request_carrying_a_private_key_is_refused_and_nothing_is_written() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing();

    let private = "-----BEGIN OPENSSH PRIVATE KEY-----\\nb3BlbnNzaC1rZXktdjEAAAAA\\n-----END OPENSSH PRIVATE KEY-----";
    let refusal = pairing.request(&pairing.signed_request("kattpish phone", private));
    assert_eq!(refusal["status"], "refused", "{refusal}");
    assert_eq!(refusal["reason"], "private_key_material");
    assert!(read(&fixture.laptop_authorized_keys()).is_empty());
    assert!(read(&fixture.remote_authorized_keys()).is_empty());
    assert!(!fixture.devices().exists());
    pairing.kill();
}

#[test]
fn revoking_a_device_removes_its_exact_line_from_every_recorded_host() {
    let fixture = Fixture::new();
    let teammate = "ssh-ed25519 AAAAteammatekey teammate@laptop\n";
    std::fs::write(fixture.laptop_authorized_keys(), teammate).unwrap();
    std::fs::write(fixture.remote_authorized_keys(), teammate).unwrap();

    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("lost phone", &sample_public_key(4)));
    let device_id = answer["device_id"].as_str().unwrap().to_string();
    pairing.finish();

    let listed = fixture.command().args(["pair", "list"]).output().unwrap();
    let listed = String::from_utf8(listed.stdout).unwrap();
    assert!(listed.contains(&device_id), "{listed}");
    assert!(listed.contains("lost phone"), "{listed}");

    let revoked = fixture
        .command()
        .args(["pair", "revoke", &device_id])
        .output()
        .unwrap();
    let report = String::from_utf8(revoked.stdout).unwrap();
    // The archive server was offline while pairing, so it was never sent the
    // key: it is absent without being asked, and nothing is left to retry.
    assert!(
        report.contains("Absent   kattpish@unreachable.example:22"),
        "{report}"
    );
    assert!(revoked.status.success(), "{report}");

    // The key is gone from the hosts that answered, and every other line is
    // exactly where it was.
    assert_eq!(
        String::from_utf8(read(&fixture.laptop_authorized_keys())).unwrap(),
        teammate
    );
    assert_eq!(
        String::from_utf8(read(&fixture.remote_authorized_keys())).unwrap(),
        teammate
    );
    let after = fixture.command().args(["pair", "list"]).output().unwrap();
    assert!(
        !String::from_utf8(after.stdout)
            .unwrap()
            .contains(&device_id)
    );
}

#[test]
fn a_recorded_key_known_hosts_no_longer_holds_is_listed_and_left_to_remove_by_hand() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("lost phone", &sample_public_key(4)));
    let device_id = answer["device_id"].as_str().unwrap().to_string();
    pairing.finish();
    assert!(
        String::from_utf8_lossy(&read(&fixture.remote_authorized_keys()))
            .contains(&format!("hmux-pairing:{device_id}"))
    );
    // known_hosts now holds another key for both servers.
    let other_key = sample_public_key(REMOTE_WIRE_PUBLIC_KEY_SEED + 1);
    let other_key = other_key.rsplit_once(' ').unwrap().0;
    std::fs::write(
        fixture.known_hosts(),
        format!("build.example {other_key}\nunreachable.example {other_key}\n"),
    )
    .unwrap();
    let unchecked = format!(
        "the key recorded for build box ({}) is not among the keys known_hosts holds for \
         build.example",
        fixture.remote_wire_fingerprint()
    );

    let listed = fixture.command().args(["pair", "list"]).output().unwrap();
    let listed = String::from_utf8(listed.stdout).unwrap();
    assert!(
        listed.contains(&format!(
            "{unchecked}. `hmux pair revoke` says how to remove this key by hand"
        )),
        "{listed}"
    );
    let listed = fixture
        .command()
        .args(["--json", "pair", "list"])
        .output()
        .unwrap();
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let hosts = listed["devices"][0]["hosts"].as_array().unwrap();
    let by_id = |id: &str| hosts.iter().find(|host| host["id"] == id).unwrap();
    assert_eq!(by_id("build")["pending"], false);
    assert_eq!(by_id("build")["failed"], false);
    assert_eq!(by_id("archive")["failed"], true);
    assert_eq!(
        by_id("build")["key_unchecked"],
        unchecked.as_str(),
        "{listed}"
    );
    assert_eq!(
        by_id("this-laptop")["key_unchecked"],
        serde_json::Value::Null,
        "{listed}"
    );

    let revoked = fixture
        .command()
        .args(["pair", "revoke", &device_id])
        .output()
        .unwrap();
    assert!(!revoked.status.success());
    let report = String::from_utf8(revoked.stdout).unwrap();
    assert!(
        report.contains(&format!(
            "{unchecked}. Nothing was removed there. If that server still has the key recorded \
             for it, trust that key and revoke again; otherwise remove the line ending \
             `hmux-pairing:{device_id}` from its authorized_keys by hand"
        )),
        "{report}"
    );
    assert!(
        String::from_utf8_lossy(&read(&fixture.remote_authorized_keys()))
            .contains(&format!("hmux-pairing:{device_id}")),
        "that server was not connected to"
    );
    let still_listed = fixture.command().args(["pair", "list"]).output().unwrap();
    assert!(
        String::from_utf8(still_listed.stdout)
            .unwrap()
            .contains(&device_id)
    );

    // Dropped only when the owner says so.
    let forgotten = fixture
        .command()
        .args(["pair", "revoke", &device_id, "--forget-unreachable"])
        .output()
        .unwrap();
    assert!(forgotten.status.success());
    let after = fixture.command().args(["pair", "list"]).output().unwrap();
    assert!(
        !String::from_utf8(after.stdout)
            .unwrap()
            .contains(&device_id)
    );
}

#[test]
fn an_installed_server_with_no_recorded_key_is_left_to_remove_by_hand() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("lost phone", &sample_public_key(4)));
    let device_id = answer["device_id"].as_str().unwrap().to_string();
    pairing.finish();
    // A record that says the key was installed, without the server's key.
    let mut registry: serde_json::Value =
        serde_json::from_slice(&read(&fixture.devices())).unwrap();
    for host in registry["devices"][0]["hosts"].as_array_mut().unwrap() {
        if host["id"] == "build" {
            host.as_object_mut().unwrap().remove("host_key_fingerprint");
        }
    }
    std::fs::write(fixture.devices(), serde_json::to_vec(&registry).unwrap()).unwrap();

    let revoked = fixture
        .command()
        .args(["pair", "revoke", &device_id])
        .output()
        .unwrap();
    assert!(!revoked.status.success());
    let report = String::from_utf8(revoked.stdout).unwrap();
    assert!(
        report.contains(&format!(
            "no host key was recorded for build box. Nothing was removed there. If that server \
             holds this device's key, remove the line ending `hmux-pairing:{device_id}` from its \
             authorized_keys by hand"
        )),
        "{report}"
    );
    assert!(
        String::from_utf8_lossy(&read(&fixture.remote_authorized_keys()))
            .contains(&format!("hmux-pairing:{device_id}"))
    );
}

#[test]
fn revocation_uses_the_current_credential_for_the_same_recorded_endpoint() {
    let fixture = Fixture::new();
    let old_key = fixture.path("old-key.pem");
    let current_key = fixture.path("current-key.pem");
    std::fs::write(&old_key, b"old").unwrap();
    std::fs::write(&current_key, b"current").unwrap();
    std::fs::write(
        fixture.inventory(),
        serde_json::to_vec(&serde_json::json!({
            "version": 3,
            "agents": [],
            "projects": [],
            "sshHosts": [{
                "id": "build",
                "name": "build box",
                "host": "build.example",
                "port": 22,
                "user": "kattpish",
                "auth": "key",
                "keyPath": old_key,
            }],
        }))
        .unwrap(),
    )
    .unwrap();

    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("moved key phone", &sample_public_key(7)));
    let device_id = answer["device_id"].as_str().unwrap().to_string();
    pairing.finish();

    std::fs::write(
        fixture.inventory(),
        serde_json::to_vec(&serde_json::json!({
            "version": 3,
            "agents": [],
            "projects": [],
            "sshHosts": [{
                "id": "build",
                "name": "build box",
                "host": "build.example",
                "port": 22,
                "user": "kattpish",
                "auth": "key",
                "keyPath": current_key,
            }],
        }))
        .unwrap(),
    )
    .unwrap();

    let revoked = fixture
        .command()
        .env("FAKE_EXPECT_IDENTITY_FILE", &current_key)
        .args(["pair", "revoke", &device_id, "--inventory"])
        .arg(fixture.inventory())
        .output()
        .unwrap();

    assert!(
        revoked.status.success(),
        "revocation did not use the current credential: {}",
        String::from_utf8_lossy(&revoked.stderr)
    );
    assert!(
        !fixture.devices().exists()
            || !String::from_utf8(read(&fixture.devices()))
                .unwrap()
                .contains(&device_id)
    );
}

#[test]
fn removal_on_an_older_server_names_the_connection_and_the_update() {
    let fixture = Fixture::new();
    let pairing = fixture.start_pairing();
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(4)));
    let id = answer["device_id"].as_str().unwrap();
    pairing.finish();
    let revoked = fixture
        .command()
        .env("FAKE_OLDER", "yes")
        .args(["pair", "revoke", id])
        .output()
        .unwrap();
    assert!(revoked.status.success());
    let report = String::from_utf8(revoked.stdout).unwrap();
    for expected in [
        "build.example",
        "couldn't check",
        "end the phone's SSH connection",
        "hmux:provision",
    ] {
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn a_busy_pairing_registry_reports_a_retryable_removal() {
    let fixture = Fixture::remote_only();
    let mut path = fixture.devices().into_os_string();
    path.push(".lock");
    let lock = std::fs::File::create(path).unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    let result = fixture
        .command()
        .args(["pair", "revoke", "phone", "--json"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["registryBusy"], true);
}

#[test]
fn access_spans_pairings_and_removes_only_restricted_copies_by_exact_key() {
    let f = Fixture::remote_only();
    f.pair_phone("first", &["build"]);
    f.pair_phone("phone", &[]);
    let log = f.path("ssh.log");
    std::fs::write(&log, "").unwrap();
    let listing = f.access();
    for device in listing["devices"].as_array().unwrap() {
        assert_eq!(device["hosts"][0]["installed"], true);
        assert_eq!(device["hosts"][1]["installed"], false);
    }
    assert!(read(&log).is_empty());
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    let other = line
        .trim_end()
        .replace("hmux-pairing:first", "a new comment");
    let key = sample_public_key(9);
    let near = format!("{}X", key.rsplit_once(' ').unwrap().0);
    let prefix = format!("# {other}\r\nssh-ed25519 unrelated {key}\n");
    let tail = format!("{near} other\r\nssh-rsa AAAA no newline");
    std::fs::write(
        f.remote_authorized_keys(),
        format!("{prefix}{other}\r\n{line}{tail}"),
    )
    .unwrap();
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert_eq!(
        read(&f.remote_authorized_keys()),
        format!("{prefix}{tail}").as_bytes()
    );
    assert!(
        !std::fs::read_to_string(log)
            .unwrap()
            .contains("unreachable.example")
    );
    for enabled in [false, true] {
        if enabled {
            assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
        }
        let saved: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
        assert_eq!(saved["devices"].as_array().unwrap().len(), 2);
        for d in saved["devices"].as_array().unwrap() {
            assert_eq!(d["hosts"].as_array().unwrap().len(), usize::from(enabled));
            if enabled {
                assert_eq!(d["hosts"][0]["installed"], true);
                assert_eq!(
                    d["hosts"][0]["host_key_fingerprint"],
                    f.remote_wire_fingerprint()
                );
            }
        }
    }
}

#[test]
fn access_reads_the_unmanaged_sentence_from_a_saved_registry() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    registry["devices"][0]["hosts"][0]["failure"] = serde_json::json!(
        "A separate entry allows this phone to connect. Remove it manually from authorized_keys."
    );
    std::fs::write(f.devices(), registry.to_string()).unwrap();

    let host = &f.access()["devices"][0]["hosts"][0];
    assert_eq!(host["installed"], true);
    assert_eq!(host["unmanaged"], true);
}

#[test]
fn access_preserves_a_personal_copy_and_reports_that_the_phone_can_still_connect() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    let key = sample_public_key(9);
    let own = format!("command=\"echo \\\"hello there\\\"\",restrict {key}\r\n\t{key}");
    std::fs::write(f.remote_authorized_keys(), format!("{line}{own}")).unwrap();
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
    assert_eq!(read(&f.remote_authorized_keys()), own.as_bytes());
    let host = &f.access()["devices"][0]["hosts"][0];
    assert_eq!(host["installed"], true);
    assert_eq!(host["unmanaged"], true);
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "unmanaged");
    assert_eq!(f.access()["devices"][0]["hosts"][0]["unmanaged"], true);
    assert_eq!(read(&f.remote_authorized_keys()), own.as_bytes());
}

#[test]
fn access_to_a_later_server_needs_a_switch_and_never_duplicates_a_key() {
    let f = Fixture::remote_only();
    let inventory = read(&f.inventory());
    std::fs::write(f.inventory(), r#"{"sshHosts":[]}"#).unwrap();
    f.pair_phone("phone", &[]);
    std::fs::write(f.inventory(), inventory).unwrap();
    assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], false);
    assert!(!f.path("ssh.log").exists());
    assert_eq!(f.switch("build", "on", "FAKE_OLDER"), "updateRequired");
    assert!(!f.remote_authorized_keys().exists());
    assert!(f.recorded_hosts().as_array().unwrap().is_empty());
    for _ in 0..2 {
        assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    }
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert_eq!(line.lines().count(), 1);
    assert!(line.contains("mobile-gateway\",restrict ssh-ed25519 "));
    assert_eq!(f.switch("build", "off", "FAKE_OLDER"), "updateRequired");
    assert_eq!(read(&f.remote_authorized_keys()), line.as_bytes());
    assert_eq!(f.recorded_hosts()[0]["installed"], true);
}

#[test]
fn access_keeps_the_last_confirmation_and_the_pin_if_a_reply_is_lost() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &[]);
    assert_eq!(f.switch("archive", "on", "FAKE_OK"), "notSent");
    assert!(f.recorded_hosts().as_array().unwrap().is_empty());
    assert_eq!(f.switch("build", "on", "FAKE_DROP_REPLY"), "unreachable");
    let host = &f.recorded_hosts()[0];
    assert_eq!(host["installed"], false);
    assert_eq!(host["host_key_fingerprint"], f.remote_wire_fingerprint());
    assert!(host["failure"].is_string());
    assert_eq!(f.access()["devices"][0]["hosts"][0]["unconfirmed"], true);
    assert!(!read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    assert_eq!(
        f.switch("build", "off", "FAKE_STALE_RECEIPT"),
        "unreachable"
    );
    assert_eq!(f.recorded_hosts()[0]["installed"], true);
    assert!(!read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.switch("build", "off", "FAKE_DROP_REPLY"), "unreachable");
    assert_eq!(f.recorded_hosts()[0]["installed"], true);
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert!(f.recorded_hosts().as_array().unwrap().is_empty());
}

#[test]
fn revoking_an_old_pairing_cannot_undo_a_later_pairing_of_the_same_key() {
    let f = Fixture::remote_only();
    f.pair_phone("first", &["build"]);
    f.pair_phone("phone", &["build"]);
    let original = read(&f.remote_authorized_keys());
    assert_eq!(String::from_utf8_lossy(&original).lines().count(), 1);
    let revoke = |id: &str| f.command().args(["pair", "revoke", id]).output().unwrap();
    assert!(revoke("first").status.success());
    assert_eq!(read(&f.remote_authorized_keys()), original);
    assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], true);
    assert!(revoke("phone").status.success());
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn a_switch_and_phone_removal_serialize_on_the_registry() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &[]);
    let mut change = f
        .command()
        .args([
            "pair",
            "set-access",
            "--device-id=phone",
            "--host-id=build",
            "--set=on",
            "--json",
        ])
        .env("FAKE_WAIT_FOR_RELEASE", f.path("release"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..500 {
        if f.remote_authorized_keys().exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(f.remote_authorized_keys().exists());
    let host = &f.recorded_hosts()[0];
    assert_eq!(host["installed"], false);
    assert_eq!(host["host_key_fingerprint"], f.remote_wire_fingerprint());
    let removal = f
        .command()
        .args(["pair", "revoke", "phone"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::fs::write(f.path("release"), "").unwrap();
    assert!(change.wait().unwrap().success());
    assert!(removal.wait_with_output().unwrap().status.success());
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert!(f.access()["devices"].as_array().unwrap().is_empty());
    assert!(
        !f.command()
            .args([
                "pair",
                "set-access",
                "--device-id=phone",
                "--host-id=build",
                "--set=on"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn edited_server_uses_the_recorded_destination_and_pin_for_removal() {
    for (field, value) in [
        ("host", serde_json::json!("new.example")),
        ("port", serde_json::json!(2200)),
        ("user", serde_json::json!("another")),
        ("id", serde_json::json!("replacement")),
    ] {
        let f = Fixture::remote_only();
        f.pair_phone("phone", &["build"]);
        let mut inventory: serde_json::Value =
            serde_json::from_slice(&read(&f.inventory())).unwrap();
        inventory["sshHosts"][0][field] = value;
        if field == "id" {
            inventory["sshHosts"][0]["port"] = serde_json::json!(2222);
        }
        std::fs::write(f.inventory(), inventory.to_string()).unwrap();
        std::fs::write(f.path("ssh.log"), "").unwrap();
        let host = &f.access()["devices"][0]["hosts"][0];
        assert_eq!(host["installed"], true, "{field}");
        assert_eq!(host["unconfirmed"], true);
        assert!(read(&f.path("ssh.log")).is_empty());
        assert_eq!(
            f.switch(host["id"].as_str().unwrap(), "off", "FAKE_OK"),
            "removed"
        );
        assert!(read(&f.remote_authorized_keys()).is_empty());
        let log = std::fs::read_to_string(f.path("ssh.log")).unwrap();
        assert!(
            log.lines().all(|l| l.contains("kattpish@build.example")
                && !l.contains("2200")
                && !l.contains("2222")),
            "{log}"
        );
        assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], false);
    }
}

#[test]
fn two_ids_for_one_endpoint_follow_the_same_switch() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let mut inventory: serde_json::Value = serde_json::from_slice(&read(&f.inventory())).unwrap();
    let mut alias = inventory["sshHosts"][0].clone();
    alias["id"] = serde_json::json!("copy");
    inventory["sshHosts"][1] = alias;
    std::fs::write(f.inventory(), inventory.to_string()).unwrap();
    for state in [true, false, true] {
        for row in f.access()["devices"][0]["hosts"].as_array().unwrap() {
            assert_eq!(row["installed"], state);
            assert_eq!(row["unconfirmed"], false);
        }
        if state {
            assert_eq!(f.switch("copy", "off", "FAKE_OK"), "removed");
        } else {
            assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
        }
    }
}

#[test]
fn secondary_file_keeps_access_and_is_never_changed() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let second = f.remote_home().join(".ssh/authorized_keys2");
    let own = format!("# note\r\n{}", sample_public_key(9));
    std::fs::write(&second, &own).unwrap();
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], true);
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    assert!(!read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(read(&second), own.as_bytes());
}

#[test]
fn pairing_replaces_the_first_entry_and_drops_the_rest() {
    let f = Fixture::remote_only();
    f.pair_phone("first", &["build"]);
    let path = f.remote_authorized_keys();
    let original = std::fs::read_to_string(&path).unwrap();
    let first = original.trim_end();
    let tail = format!("{}\n# end", sample_public_key(10));
    std::fs::write(
        &path,
        format!("# start\r\n{first}\r\n# middle\n{first}\n{tail}"),
    )
    .unwrap();
    let answer = f.pair_build("phone", &["--writable"]);
    assert!(answer["failure"].is_null());
    let registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    let latest = registry["devices"][1]["authorized_keys_entry"]
        .as_str()
        .unwrap();
    assert!(latest.contains("--role controller --allow-create"));
    assert_eq!(
        read(&path),
        format!("# start\r\n{latest}\r\n# middle\n{tail}").as_bytes()
    );
}

#[test]
fn pairing_reports_personal_priority_in_the_answer_and_after_reload() {
    for position in ["alone", "first", "last"] {
        let f = Fixture::remote_only();
        let path = f.remote_authorized_keys();
        let own = format!("{}\r\n", sample_public_key(9));
        let mut contents = own.clone();
        if position != "alone" {
            f.pair_phone("first", &["build"]);
            let line = std::fs::read_to_string(&path).unwrap();
            contents = if position == "first" {
                format!("{own}{line}")
            } else {
                format!("{line}{own}")
            };
        }
        std::fs::write(&path, &contents).unwrap();
        let host = f.pair_build("phone", &["--writable"]);
        if position == "last" {
            assert!(host["failure"].is_null());
        } else {
            assert_eq!(host["failure"], "unmanaged");
        }
        for device in f.access()["devices"].as_array().unwrap() {
            assert_eq!(device["hosts"][0]["unmanaged"], position != "last");
        }
        assert!(std::fs::read_to_string(&path).unwrap().contains(&own));
    }
}

#[test]
fn recognizes_every_recorded_command_and_legacy_controller_only() {
    let f = Fixture::remote_only();
    f.pair_build("first", &["--forced-command", "my custom gateway"]);
    let path = f.remote_authorized_keys();
    let custom = std::fs::read_to_string(&path).unwrap();
    f.pair_build("phone", &["--writable"]);
    let latest = std::fs::read_to_string(&path).unwrap();
    assert!(!latest.contains("my custom gateway"));
    let legacy = latest.replace(" --allow-create", "");
    let own = custom.replace("my custom gateway", "my custom gateway too");
    std::fs::write(&path, format!("{custom}{legacy}{latest}{own}")).unwrap();
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
    assert_eq!(read(&path), own.as_bytes());
}

#[test]
fn ambiguous_lines_are_preserved_without_claiming_absence() {
    for options in [r#"command="a\\" x""#, r#"command="broken"#] {
        let f = Fixture::remote_only();
        f.pair_phone("phone", &["build"]);
        let path = f.remote_authorized_keys();
        let line = format!("{options} {}", sample_public_key(9));
        std::fs::write(&path, &line).unwrap();
        assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
        assert_eq!(read(&path), line.as_bytes());
    }
}

#[test]
fn selects_newest_confirmed_pin_and_refuses_a_different_identity() {
    let f = Fixture::remote_only();
    for id in ["first", "phone", "attempt"] {
        f.pair_phone(id, &["build"]);
    }
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    for index in [0, 2] {
        registry["devices"][index]["hosts"][0]["host_key_fingerprint"] =
            serde_json::json!(fingerprint_of(&sample_public_key(4)));
    }
    registry["devices"][2]["hosts"][0]["installed"] = serde_json::json!(false);
    registry["devices"].as_array_mut().unwrap().reverse();
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    let before = read(&f.devices());
    assert_eq!(f.switch("build", "off", "FAKE_CHANGED"), "identityChanged");
    assert_eq!(read(&f.devices()), before);
    assert!(!read(&f.remote_authorized_keys()).is_empty());
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn unconfirmed_removal_does_not_need_another_grant() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &[]);
    assert_eq!(f.switch("archive", "on", "FAKE_OK"), "notSent");
    assert_eq!(f.switch("build", "on", "FAKE_OLDER"), "updateRequired");
    assert_eq!(f.switch("build", "on", "FAKE_DROP_REPLY"), "unreachable");
    assert_eq!(f.access()["devices"][0]["hosts"][0]["unconfirmed"], true);
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn edited_server_and_its_duplicate_keep_the_original_removal_target() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let mut inventory: serde_json::Value = serde_json::from_slice(&read(&f.inventory())).unwrap();
    inventory["sshHosts"][0]["host"] = serde_json::json!("new.example");
    inventory["sshHosts"][1] = inventory["sshHosts"][0].clone();
    inventory["sshHosts"][1]["id"] = serde_json::json!("duplicate");
    std::fs::write(f.inventory(), inventory.to_string()).unwrap();
    for row in f.access()["devices"][0]["hosts"].as_array().unwrap() {
        assert_eq!(row["installed"], true);
        assert_eq!(row["unconfirmed"], true);
    }
    assert_eq!(f.switch("duplicate", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn removing_both_pairings_uses_the_last_confirmed_host_key_in_either_order() {
    for order in [["old", "new"], ["new", "old"]] {
        let f = Fixture::remote_only();
        f.pair_phone("old", &["build"]);
        f.pair_phone("new", &["build"]);
        let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
        registry["devices"][0]["hosts"][0]["host_key_fingerprint"] =
            serde_json::json!(fingerprint_of(&sample_public_key(4)));
        std::fs::write(f.devices(), registry.to_string()).unwrap();
        for (index, id) in order.iter().enumerate() {
            let result = f.command().args(["pair", "revoke", id]).output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(read(&f.remote_authorized_keys()).is_empty(), index == 1);
        }
    }
}

#[test]
fn removal_uses_the_same_complete_inventory_as_the_list() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &["build"]);
    let mut inventory: serde_json::Value = serde_json::from_slice(&read(&f.inventory())).unwrap();
    inventory["sshHosts"][1]["port"] = serde_json::json!("unrelated invalid port");
    std::fs::write(f.inventory(), inventory.to_string()).unwrap();
    let before = read(&f.devices());
    std::fs::write(f.path("ssh.log"), "").unwrap();
    let result = f
        .command()
        .args([
            "pair",
            "set-access",
            "--device-id=phone",
            "--host-id=build",
            "--set=off",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("could not parse"));
    assert_eq!(read(&f.devices()), before);
    assert!(read(&f.path("ssh.log")).is_empty());
    inventory["sshHosts"][1]["port"] = serde_json::json!(22);
    std::fs::write(f.inventory(), inventory.to_string()).unwrap();
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn separate_routes_do_not_share_a_switch_or_erase_the_other_pin() {
    let f = Fixture::with_routes("jump-b");
    f.pair_phone("phone", &["build", "other"]);
    let second = f.path("remote-home-b/.ssh/authorized_keys");
    let before = read(&f.remote_authorized_keys());
    assert!(!before.is_empty());
    assert_eq!(f.switch("other", "off", "FAKE_OK"), "removed");
    assert!(read(&second).is_empty());
    assert_eq!(read(&f.remote_authorized_keys()), before);
    let access = f.access();
    let rows = &access["devices"][0]["hosts"];
    assert_eq!(rows[0]["installed"], true);
    assert_eq!(rows[1]["installed"], false);
    assert_eq!(rows[1]["unconfirmed"], false);
    assert_eq!(f.switch("other", "on", "FAKE_OK"), "added");
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert!(!read(&second).is_empty());
}

#[test]
fn separate_routes_do_not_skip_revocation_on_a_different_machine() {
    let f = Fixture::with_routes("jump-b");
    f.pair_phone("phone", &["other"]);
    f.pair_phone("old", &["build"]);
    assert!(
        f.command()
            .args(["pair", "revoke", "old"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(read(&f.remote_authorized_keys()).is_empty());
    assert!(!read(&f.path("remote-home-b/.ssh/authorized_keys")).is_empty());
    assert_eq!(f.access()["devices"][0]["hosts"][1]["installed"], true);
}

#[test]
fn matching_routes_or_matching_pins_share_access() {
    for alias in ["jump-a", "jump-copy"] {
        let f = Fixture::with_routes(alias);
        f.pair_phone("old", &["build"]);
        let access = f.access();
        let other = &access["devices"][0]["hosts"][1];
        assert_eq!(other["installed"], alias == "jump-a");
        assert_eq!(other["unconfirmed"], false);
        f.pair_phone("phone", &["other"]);
        assert!(
            f.command()
                .args(["pair", "revoke", "old"])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!read(&f.remote_authorized_keys()).is_empty());
        assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], true);
        f.pair_phone("again", &["build"]);
        assert_eq!(f.switch("other", "off", "FAKE_OK"), "removed");
        assert!(read(&f.remote_authorized_keys()).is_empty());
        for device in f.access()["devices"].as_array().unwrap() {
            for row in device["hosts"].as_array().unwrap() {
                assert_eq!(row["installed"], false);
                assert_eq!(row["unconfirmed"], false);
            }
        }
        assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
        assert_eq!(f.access()["devices"][0]["hosts"][1]["installed"], true);
    }
}

#[test]
fn older_row_grants_only_the_newest_pairings_rights() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    f.pair_phone("newer", &[]);
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    registry["devices"].as_array_mut().unwrap().reverse();
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    let watch = registry["devices"][0]["authorized_keys_entry"]
        .as_str()
        .unwrap();
    assert!(!watch.contains("--role controller"));
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    assert_eq!(
        read(&f.remote_authorized_keys()),
        format!("{watch}\n").as_bytes()
    );
}

#[test]
fn pairing_and_on_write_a_usable_line_despite_a_broken_or_secondary_copy() {
    for secondary in [false, true] {
        let f = Fixture::remote_only();
        let path = f.remote_authorized_keys();
        let other = path.with_file_name("authorized_keys2");
        let broken = format!("command=\"broken {}\r\n", sample_public_key(9));
        let primary = if secondary { "# header\n" } else { &broken };
        std::fs::write(&path, primary).unwrap();
        let personal = sample_public_key(9);
        if secondary {
            std::fs::write(&other, &personal).unwrap();
        }
        assert!(f.pair_build("phone", &[])["failure"].is_null());
        let registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
        let entry = registry["devices"][0]["authorized_keys_entry"]
            .as_str()
            .unwrap();
        for pairing in [true, false] {
            if !pairing {
                assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
            }
            assert_eq!(read(&path), format!("{primary}{entry}\n").as_bytes());
            assert_eq!(f.switch("build", "off", "FAKE_OK"), "unmanaged");
            assert_eq!(read(&path), primary.as_bytes());
            if secondary {
                assert_eq!(read(&other), personal.as_bytes());
            }
        }
    }
}

#[test]
fn released_v1_requests_can_pair_twice_and_remove_the_second_pairing() {
    // Keep the released reader and requests independent of the current wire types.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Connections {
        Ended,
        Pending,
        Unchecked,
    }

    #[derive(serde::Deserialize)]
    struct Receipt {
        version: u32,
        installed: bool,
        already_present: bool,
        authorized_keys_path: String,
        connections: Option<Connections>,
    }

    let first = r#"{"version":1,"entry":"command=\"\\\"$HOME/.local/bin/hmux\\\" mobile-gateway\",restrict ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJ hmux-pairing:first"}"#;
    let second = r#"{"version":1,"entry":"command=\"\\\"$HOME/.local/bin/hmux\\\" mobile-gateway --role controller --allow-create\",restrict ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJ hmux-pairing:second"}"#;
    let f = Fixture::remote_only();
    let path = f.remote_authorized_keys();
    for (verb, request) in [
        ("apply-authorized-key", first),
        ("apply-authorized-key", second),
        ("remove-authorized-key", second),
    ] {
        let output = f.key_request(verb, request);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: Receipt = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt.version, 1);
        assert!(receipt.installed);
        assert!(!receipt.already_present);
        assert_eq!(Path::new(&receipt.authorized_keys_path), path);
        if verb == "remove-authorized-key" {
            assert!(receipt.connections.is_some());
            assert!(read(&path).is_empty());
        } else {
            assert!(receipt.connections.is_none());
            let wire: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(wire.get("connections").is_none());
            assert_eq!(
                f.remote_home().join(".hmux/key-removal.json").exists(),
                request == second,
                "only the v1 add that raises rights must end gateways"
            );
            let json: serde_json::Value = serde_json::from_str(request).unwrap();
            assert_eq!(
                read(&path),
                format!("{}\n", json["entry"].as_str().unwrap()).as_bytes()
            );
        }
    }
}

#[test]
fn access_v1_uses_the_second_authorized_key_protocol() {
    let f = Fixture::remote_only();
    f.pair_phone("phone", &[]);
    for (state, expected) in [("on", "added"), ("off", "removed")] {
        assert_eq!(f.switch("build", state, "FAKE_ACCESS_V1"), expected);
        let request: serde_json::Value =
            serde_json::from_slice(&read(&f.remote_home().join("request.json"))).unwrap();
        assert_eq!(request["version"], 2);
        assert!(request.get("replace_only").is_none());
    }
}

#[test]
fn losing_the_reply_from_a_second_route_preserves_the_confirmed_grant() {
    let f = Fixture::with_routes("jump-copy");
    f.pair_phone("phone", &["build"]);
    assert_eq!(f.switch("other", "on", "FAKE_DROP_REPLY"), "unreachable");
    let access = f.access();
    for row in access["devices"][0]["hosts"].as_array().unwrap() {
        assert_eq!(row["installed"], true);
    }
    assert_eq!(f.switch("other", "off", "FAKE_OK"), "removed");
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn a_lone_pin_without_failure_text_still_needs_removal() {
    let f = Fixture::with_routes("jump-b");
    f.pair_phone("phone", &["build"]);
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    let host = &mut registry["devices"][0]["hosts"][0];
    host["installed"] = serde_json::json!(false);
    host.as_object_mut().unwrap().remove("failure");
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    let access = f.access();
    let rows = &access["devices"][0]["hosts"];
    assert_eq!(rows[0]["unconfirmed"], true);
    assert_eq!(rows[1]["unconfirmed"], false);
    assert!(
        f.command()
            .args(["pair", "revoke", "phone"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

fn assert_gateway_ended(gateway: Child, operation: &str) {
    // Closing stdin also lets a gateway exit when the regression is present.
    let output = gateway.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("a phone key was removed"),
        "the typing gateway did not end on {operation}"
    );
}

#[test]
fn pairing_watch_only_ends_an_open_typing_gateway_before_answering() {
    let f = Fixture::remote_only();
    f.pair_build("typing", &["--writable"]);
    assert!(!f.remote_home().join(".hmux/key-removal.json").exists());
    let gateway = f.typing_gateway();
    f.pair_build("watch", &[]);
    assert_gateway_ended(gateway, "watch-only pairing");
    let watch = read(&f.remote_authorized_keys());
    assert!(!String::from_utf8_lossy(&watch).contains("--role controller"));
    f.withdraw("typing");
    assert_eq!(read(&f.remote_authorized_keys()), watch);
}

#[test]
fn on_keeps_an_unchanged_gateway_then_reports_the_watch_only_downgrade() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    let mut gateway = f.typing_gateway();
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    assert!(gateway.try_wait().unwrap().is_none());
    assert!(!f.remote_home().join(".hmux/key-removal.json").exists());
    f.pair_phone("watch", &[]);
    let outcome = f.switch("build", "on", "FAKE_OK");
    assert_gateway_ended(gateway, "On");
    assert_eq!(outcome, "connectionsPending");
    assert_eq!(f.access()["devices"][0]["hosts"][0]["installed"], true);
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert!(!line.contains("--role controller"));
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
}

#[test]
fn on_reports_a_rights_change_in_any_managed_copy_but_ignores_personal_options() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    let path = f.remote_authorized_keys();
    let typing = std::fs::read_to_string(&path).unwrap();
    let watch = typing.replace(" --role controller --allow-create", "");
    let personal = format!("command=\"my gateway\",restrict {}", sample_public_key(9));
    let removal = f.remote_home().join(".hmux/key-removal.json");
    let apply = || {
        let request = serde_json::json!({"version": 2, "entry": typing.trim_end()});
        let output = f.key_request("apply-authorized-key", &request.to_string());
        assert!(output.status.success());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    for original in [
        personal.clone(),
        format!("{typing}{personal}"),
        format!(
            "{}{personal}",
            typing.replace("hmux-pairing:phone", "other marker")
        ),
    ] {
        std::fs::write(&path, &original).unwrap();
        let receipt = apply();
        assert_eq!(receipt["unmanaged"], true);
        assert!(receipt.get("connections").is_none());
        assert!(!removal.exists());
        assert_eq!(
            read(&path),
            if original == personal {
                personal.clone()
            } else {
                format!("{typing}{personal}")
            }
            .as_bytes()
        );
    }
    std::fs::write(&path, format!("{typing}{watch}{personal}")).unwrap();
    let receipt = apply();
    assert_eq!(receipt["version"], 2);
    assert_eq!(receipt["installed"], true);
    assert_eq!(receipt["already_present"], false);
    assert_eq!(receipt["unmanaged"], true);
    assert!(receipt["connections"].is_string());
    assert!(removal.exists());
    assert_eq!(read(&path), format!("{typing}{personal}").as_bytes());

    // A personal copy must not hide the gateway result of a managed rewrite.
    std::fs::write(&path, format!("{watch}{personal}")).unwrap();
    assert_eq!(
        f.switch("build", "on", "FAKE_PENDING_CONNECTION"),
        "connectionsPending"
    );
    assert_eq!(f.access()["devices"][0]["hosts"][0]["unmanaged"], true);
    assert_eq!(read(&path), format!("{typing}{personal}").as_bytes());
}

#[test]
fn on_accepts_a_connection_warning_only_for_a_written_line() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    f.pair_phone("watch", &[]);
    assert_eq!(
        f.switch("build", "on", "FAKE_PENDING_CONNECTION"),
        "connectionsPending"
    );
    assert_eq!(
        f.switch("build", "on", "FAKE_SPURIOUS_CONNECTION"),
        "unreachable"
    );
}

#[test]
fn withdrawing_ends_the_typing_gateway_even_when_only_the_marker_changed() {
    let f = Fixture::remote_only();
    f.pair_build("typing", &["--writable"]);
    let mut gateway = f.typing_gateway();
    f.pair_build("other", &["--writable"]);
    assert!(gateway.try_wait().unwrap().is_none());
    assert!(!f.remote_home().join(".hmux/key-removal.json").exists());
    let unchanged = read(&f.remote_authorized_keys());
    let result = f
        .command()
        .args(["pair", "revoke", "typing", "--json"])
        .output()
        .unwrap();
    assert_gateway_ended(gateway, "withdrawal");
    assert!(result.status.success());
    assert_eq!(read(&f.remote_authorized_keys()), unchanged);
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let host = &report["hosts"][0];
    assert_eq!(host["skipped"], false);
    assert_eq!(host["removed"], false);
    // A gateway started without sshd cannot verify the transport.
    assert_eq!(host["connections"], "unchecked");
    assert!(host["connectionWarning"].is_string());
}

#[test]
fn withdrawing_retries_gateway_shutdown_after_the_line_was_already_restored() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--writable"]);
    let lost = f
        .command()
        .args(["pair", "revoke", "invite"])
        .env("FAKE_DROP_REPLY", "yes")
        .output()
        .unwrap();
    assert!(!lost.status.success());
    assert_eq!(read(&f.remote_authorized_keys()), watch);
    let removal = f.remote_home().join(".hmux/key-removal.json");
    let count = || {
        serde_json::from_slice::<serde_json::Value>(&read(&removal)).unwrap()["count"]
            .as_u64()
            .unwrap()
    };
    let before = count();
    let retry = f
        .command()
        .args(["pair", "revoke", "invite", "--json"])
        .env("FAKE_PENDING_CONNECTION", "yes")
        .output()
        .unwrap();
    assert!(
        retry.status.success(),
        "{}",
        String::from_utf8_lossy(&retry.stdout)
    );
    assert_eq!(read(&f.remote_authorized_keys()), watch);
    assert_eq!(
        count(),
        before + 1,
        "retry did not publish a new gateway shutdown"
    );
    let report: serde_json::Value = serde_json::from_slice(&retry.stdout).unwrap();
    let host = &report["hosts"][0];
    assert_eq!(host["skipped"], false);
    assert_eq!(host["removed"], false);
    assert_eq!(host["connections"], "pending");
    assert!(host["connectionWarning"].is_string());
}

#[test]
fn withdrawing_typing_restores_watch_only() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--writable"]);
    f.withdraw("invite");
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert!(
        !line.contains("--role controller"),
        "withdrawn typing rights survived"
    );
    assert_eq!(line.as_bytes(), watch);
}

#[test]
fn withdrawing_watch_only_restores_typing() {
    let f = Fixture::remote_only();
    f.pair_build("typing", &["--writable"]);
    let typing = read(&f.remote_authorized_keys());
    f.pair_build("invite", &[]);
    f.withdraw("invite");
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert!(
        line.contains("--role controller --allow-create"),
        "typing rights were not restored"
    );
    assert_eq!(line.as_bytes(), typing);
}

#[test]
fn withdrawing_uses_only_the_newest_remaining_installation_on_that_server() {
    let f = Fixture::with_routes("jump-b");
    f.pair_build("old", &["--writable"]);
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--forced-command", "withdraw this command"]);
    f.pair_phone("elsewhere", &["other"]);
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    registry["devices"].as_array_mut().unwrap().reverse();
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    f.withdraw("invite");
    assert_eq!(read(&f.remote_authorized_keys()), watch);
}

#[test]
fn withdrawing_uses_the_newest_possible_installation_when_a_confirmed_one_remains() {
    let f = Fixture::remote_only();
    f.pair_build("typing", &["--writable"]);
    f.pair_build("invite", &["--writable"]);
    f.pair_watch_with_lost_reply();
    let watch = read(&f.remote_authorized_keys());
    f.withdraw("invite");
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert!(
        !line.contains("--role controller"),
        "withdrawal restored typing after a lost watch-only reply"
    );
    assert_eq!(line.as_bytes(), watch);
}

#[test]
fn withdrawing_does_not_share_a_key_with_only_an_unconfirmed_pairing() {
    let f = Fixture::remote_only();
    f.pair_build("typing", &["--writable"]);
    f.pair_watch_with_lost_reply();
    let result = f
        .command()
        .args(["pair", "revoke", "typing", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["hosts"][0]["removed"], true);
    assert!(read(&f.remote_authorized_keys()).is_empty());
}

#[test]
fn withdrawing_retries_with_the_same_rights_when_pairing_times_tie() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    f.pair_build("watch", &[]);
    f.pair_build("invite", &["--writable"]);
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    for pairing in registry["devices"].as_array_mut().unwrap() {
        pairing["paired_at_unix_ms"] = serde_json::json!(42);
    }
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    let lost = f
        .command()
        .args(["pair", "revoke", "invite"])
        .env("FAKE_DROP_REPLY", "yes")
        .output()
        .unwrap();
    assert!(!lost.status.success());
    let first = read(&f.remote_authorized_keys());
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    registry["devices"].as_array_mut().unwrap().reverse();
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    f.withdraw("invite");
    assert_eq!(
        read(&f.remote_authorized_keys()),
        first,
        "retry changed rights for tied pairings"
    );
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    assert_eq!(read(&f.remote_authorized_keys()), first);
}

#[test]
fn withdrawing_retries_a_failed_rights_change() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--writable"]);
    let typing = read(&f.remote_authorized_keys());
    let failed = f
        .command()
        .args(["pair", "revoke", "invite", "--json"])
        .env("FAKE_OFFLINE_AFTER_PROBE", "yes")
        .output()
        .unwrap();
    assert!(
        !failed.status.success(),
        "withdrawal succeeded without the server"
    );
    let report: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert!(report["hosts"][0]["failure"].is_string());
    assert_eq!(f.access()["devices"].as_array().unwrap().len(), 2);
    assert_eq!(read(&f.remote_authorized_keys()), typing);
    f.withdraw("invite");
    assert_eq!(read(&f.remote_authorized_keys()), watch);
    assert_eq!(f.access()["devices"].as_array().unwrap().len(), 1);
}

#[test]
fn withdrawing_never_installs_a_missing_line_or_rewrites_a_personal_key() {
    for contents in [String::new(), format!("# note\r\n{}", sample_public_key(9))] {
        let f = Fixture::remote_only();
        f.pair_build("watch", &[]);
        f.pair_build("invite", &["--writable"]);
        std::fs::write(f.remote_authorized_keys(), &contents).unwrap();
        f.withdraw("invite");
        assert_eq!(read(&f.remote_authorized_keys()), contents.as_bytes());
        assert!(
            f.remote_home().join(".hmux/key-removal.json").exists(),
            "withdrawal missed open gateways when the managed line was absent"
        );
    }
}

#[test]
fn withdrawing_on_an_older_server_sends_the_original_exact_line() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    f.pair_build("invite", &["--writable"]);
    let typing = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    let result = f
        .command()
        .args(["pair", "revoke", "invite"])
        .env("FAKE_OLDER", "yes")
        .output()
        .unwrap();
    assert!(result.status.success());
    let request: serde_json::Value =
        serde_json::from_slice(&read(&f.remote_home().join("legacy-request.json"))).unwrap();
    assert_eq!(request["version"], 1);
    assert_eq!(request["entry"], typing.trim_end());
    assert!(request.get("replace_only").is_none());
    assert!(
        std::fs::read_to_string(f.path("ssh.log"))
            .unwrap()
            .contains("remove-authorized-key")
    );
}

#[test]
fn retrying_on_replaces_typing_after_a_watch_only_pairing() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
    assert_eq!(f.switch("build", "on", "FAKE_DROP_REPLY"), "unreachable");
    f.pair_phone("watch", &[]);
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "added");
    let line = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    assert!(
        !line.contains("--role controller"),
        "On kept the previous typing rights"
    );
    assert_eq!(line.lines().count(), 1);
    let registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    assert_eq!(
        line.trim_end(),
        registry["devices"][1]["authorized_keys_entry"]
    );
}

#[test]
fn retrying_on_updates_the_first_managed_copy_and_leaves_personal_bytes() {
    let f = Fixture::remote_only();
    f.pair_build("old", &[]);
    let old = std::fs::read_to_string(f.remote_authorized_keys())
        .unwrap()
        .trim_end()
        .replace("hmux-pairing:old", "another computer");
    f.pair_build("phone", &["--writable"]);
    let typing = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    let personal = format!("command=\"my command\",restrict {}", sample_public_key(9));
    std::fs::write(
        f.remote_authorized_keys(),
        format!("# start\r\n{old}\r\n# note\n{old}\n{personal}"),
    )
    .unwrap();
    assert_eq!(f.switch("build", "on", "FAKE_OK"), "unmanaged");
    assert_eq!(
        read(&f.remote_authorized_keys()),
        format!("# start\r\n{}\r\n# note\n{personal}", typing.trim_end()).as_bytes()
    );
}

#[test]
fn withdrawing_restores_the_laptop_entry_too() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--writable"]);
    std::fs::copy(f.remote_authorized_keys(), f.laptop_authorized_keys()).unwrap();
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    for device in registry["devices"].as_array_mut().unwrap() {
        device["hosts"][0]["this_laptop"] = serde_json::json!(true);
    }
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    f.withdraw("invite");
    assert_eq!(read(&f.laptop_authorized_keys()), watch);
}

#[test]
fn withdrawing_after_a_lost_reply_retries_without_adding_a_missing_line() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = read(&f.remote_authorized_keys());
    f.pair_build("invite", &["--writable"]);
    let lost = f
        .command()
        .args(["pair", "revoke", "invite"])
        .env("FAKE_DROP_REPLY", "yes")
        .output()
        .unwrap();
    assert!(!lost.status.success());
    assert_eq!(read(&f.remote_authorized_keys()), watch);
    assert_eq!(f.access()["devices"].as_array().unwrap().len(), 2);
    std::fs::remove_file(f.remote_authorized_keys()).unwrap();
    f.withdraw("invite");
    assert!(!f.remote_authorized_keys().exists());
}

#[test]
fn replace_only_distinguishes_a_missing_managed_line_from_an_unchanged_one() {
    let f = Fixture::remote_only();
    let entry = format!(
        "command=\"hmux mobile-gateway\",restrict {} hmux-pairing:watch",
        sample_public_key(9)
    );
    let request = serde_json::json!({"version": 2, "entry": entry, "replace_only": true});
    let path = f.remote_authorized_keys();
    for contents in [None, Some(sample_public_key(9)), Some(entry.clone())] {
        if let Some(line) = &contents {
            std::fs::write(&path, line).unwrap();
        }
        let output = f.key_request("remove-authorized-key", &request.to_string());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt["version"], 2);
        assert_eq!(receipt["installed"], false);
        assert_eq!(
            receipt["already_present"],
            contents.as_ref() == Some(&entry)
        );
        assert!(receipt["connections"].is_string());
        assert_eq!(std::fs::read_to_string(&path).ok(), contents);
        assert!(f.remote_home().join(".hmux/key-removal.json").exists());
    }
}

#[test]
fn withdrawing_sends_a_checked_replace_only_flag() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    let watch = std::fs::read_to_string(f.remote_authorized_keys()).unwrap();
    f.pair_build("invite", &["--forced-command", "invite command"]);
    let result = f
        .command()
        .args(["pair", "revoke", "invite"])
        .env("FAKE_ACCESS_V1", "yes")
        .output()
        .unwrap();
    assert!(result.status.success());
    let request: serde_json::Value =
        serde_json::from_slice(&read(&f.remote_home().join("request.json"))).unwrap();
    assert_eq!(request["version"], 2);
    assert_eq!(request["replace_only"], true);
    assert_eq!(request["entry"], watch.trim_end());
    assert_eq!(
        request["recorded_options"][0],
        "command=\"invite command\",restrict"
    );
    assert_eq!(read(&f.remote_authorized_keys()), watch.as_bytes());
    for (field, value) in [
        ("version", serde_json::json!(1)),
        ("entry", serde_json::json!(sample_public_key(9))),
        ("replace_only", serde_json::json!(sample_public_key(9))),
        (
            "recorded_options",
            serde_json::json!(["command=\"invite command\""]),
        ),
    ] {
        let mut request = request.clone();
        request[field] = value;
        let output = f.key_request("remove-authorized-key", &request.to_string());
        assert!(!output.status.success(), "{field}");
        assert_eq!(read(&f.remote_authorized_keys()), watch.as_bytes());
    }
}

#[test]
fn withdrawing_rejects_unrestricted_laptop_replacements() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    f.pair_build("invite", &["--writable"]);
    let typing = read(&f.remote_authorized_keys());
    std::fs::write(f.laptop_authorized_keys(), &typing).unwrap();
    let mut registry: serde_json::Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    for device in registry["devices"].as_array_mut().unwrap() {
        device["hosts"][0]["this_laptop"] = serde_json::json!(true);
    }
    registry["devices"][0]["authorized_keys_entry"] = serde_json::json!(sample_public_key(9));
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    let result = f
        .command()
        .args(["pair", "revoke", "invite"])
        .output()
        .unwrap();
    assert!(
        !result.status.success(),
        "unrestricted replacement accepted"
    );
    assert_eq!(read(&f.laptop_authorized_keys()), typing);
    assert_eq!(f.access()["devices"].as_array().unwrap().len(), 2);
}

#[test]
fn withdrawing_by_id_removes_that_pairing_and_keeps_one_with_the_same_name() {
    let f = Fixture::remote_only();
    f.pair_build("first", &[]);
    let pairing = f.start_pairing_with(&[
        "--remote-only",
        "--device-id",
        "second",
        "--host-ids",
        "build",
    ]);
    let answer = pairing.request(&pairing.signed_request("first", &sample_public_key(8)));
    assert_eq!(answer["hosts"][0]["installed"], true);
    assert!(pairing.finish().0);
    let devices = || {
        serde_json::from_slice::<serde_json::Value>(&read(&f.devices())).unwrap()["devices"].take()
    };
    let second = devices()[1].take();
    assert_eq!(second["device_id"], "second");
    assert_eq!(second["device_name"], "first");
    let result = f
        .command()
        .args(["pair", "revoke", "first", "--json"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["deviceId"], "first");
    assert_eq!(report["hosts"][0]["removed"], true);
    assert_eq!(devices(), serde_json::json!([second]));
    assert_eq!(
        std::fs::read_to_string(f.remote_authorized_keys()).unwrap(),
        format!("{}\n", second["authorized_keys_entry"].as_str().unwrap())
    );
}

#[test]
fn withdrawing_keeps_the_connection_warning_without_claiming_removal() {
    let f = Fixture::remote_only();
    f.pair_build("watch", &[]);
    f.pair_build("invite", &["--writable"]);
    let result = f
        .command()
        .args(["pair", "revoke", "invite", "--json"])
        .env("FAKE_PENDING_CONNECTION", "yes")
        .output()
        .unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let host = &report["hosts"][0];
    assert_eq!(host["removed"], false);
    assert_eq!(host["connections"], "pending");
    assert!(host["connectionWarning"].is_string());
    assert!(host["failure"].is_null());
}
