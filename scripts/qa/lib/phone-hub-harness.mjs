// A scripted phone against a phone hub, through a local relay, for whichever
// process hosts the hub (#1246).
//
// The phone is the phone app's own transport (`mobile/src-tauri/examples/
// phone_script.rs`): it dials the relay with the hub's `server_id`, pins the
// hub's certificate and sends each request with a device token, as a paired
// phone does. This module starts the relay, pairs that phone into the hub's
// identity directory before the host starts, reads what the host made of
// the identity, and runs a script. Starting and stopping the host is its own
// runner's job: the desktop app's QA runner, also for the backend it starts.
//
// Everything runs in disposable roots the caller makes. Nothing here signals
// a process it did not start: the relay is stopped by the process group it
// was given.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";

export const DEVICES_FILE = "hub-devices.json";
export const SERVER_ID_FILE = "hub-server-id";
export const CERTIFICATE_FILE = "hub-certificate.der";
const PRIVATE_KEY_FILE = "hub-certificate-key.der";
/** What an app writes when the person turns its hub on (`src-tauri/src/hub/autostart.rs`). */
const AUTOSTART_FILE = "hub-autostart.json";
const DEVICES_VERSION = 1;

/** The fingerprint the phone pins: `SHA256:` and the DER's unpadded base64 digest. */
export function certificateFingerprint(der) {
  const digest = crypto.createHash("sha256").update(der).digest("base64");
  return `SHA256:${digest.replace(/=+$/, "")}`;
}

/** What the hub's host made of its identity in `directory`. */
export function readHubIdentity(directory) {
  const serverId = fs.readFileSync(path.join(directory, SERVER_ID_FILE), "utf8").trim();
  const der = fs.readFileSync(path.join(directory, CERTIFICATE_FILE));
  if (!serverId) throw new Error(`${SERVER_ID_FILE} is empty`);
  return { serverId, fingerprint: certificateFingerprint(der) };
}

/**
 * Leave `directory` as an app does that hosted its hub on `relay`: the
 * identity it made (`identity.rs`) and the record that its hub is on.
 */
export function hostedByAnApp(directory, { relay, address = "127.0.0.1" }) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const write = (name, bytes) => fs.writeFileSync(path.join(directory, name), bytes, { mode: 0o600, flag: "wx" });
  const { privateKey } = crypto.generateKeyPairSync("ec", { namedCurve: "P-256" });
  write(PRIVATE_KEY_FILE, privateKey.export({ type: "pkcs8", format: "der" }));
  write(CERTIFICATE_FILE, execFileSync("openssl", ["req", "-x509", "-new", "-days", "3650",
    "-key", path.join(directory, PRIVATE_KEY_FILE), "-keyform", "DER",
    "-subj", "/CN=Hebbian hub", "-addext", "subjectAltName=DNS:hebbian-hub.local", "-outform", "DER"]));
  write(SERVER_ID_FILE, crypto.randomBytes(16).toString("base64url"));
  write(AUTOSTART_FILE, `${JSON.stringify({ hub_autostart_version: 1, address, relay_endpoint: relay })}\n`);
}

/**
 * Pair a scripted phone into the hub's device registry, before the host
 * starts: the host is the registry's only writer while it runs. Devices
 * already paired stay. Returns the new device's token.
 */
export function pairScriptedPhone(directory, { label = "Scripted phone" } = {}) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  const file = path.join(directory, DEVICES_FILE);
  const document = fs.existsSync(file)
    ? JSON.parse(fs.readFileSync(file, "utf8"))
    : { hub_devices_version: DEVICES_VERSION, devices: [] };
  if (document.hub_devices_version !== DEVICES_VERSION) {
    throw new Error(`${DEVICES_FILE} has version ${document.hub_devices_version}`);
  }
  const device = {
    device_id: `scripted-${crypto.randomBytes(8).toString("hex")}`,
    label,
    token: crypto.randomBytes(32).toString("base64url"),
    // The person allowed it in the app, so its answers count.
    answers_allowed_at_ms: Date.now(),
  };
  document.devices.push(device);
  const temporary = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, `${JSON.stringify(document)}\n`, { mode: 0o600 });
  fs.renameSync(temporary, file);
  return { deviceId: device.device_id, token: device.token };
}

async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function accepting(port, deadline) {
  while (Date.now() < deadline) {
    const reached = await new Promise((resolve) => {
      const socket = net.connect({ host: "127.0.0.1", port });
      socket.once("connect", () => {
        socket.destroy();
        resolve(true);
      });
      socket.once("error", () => resolve(false));
    });
    if (reached) return true;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  return false;
}

/**
 * Start `dure-relay` on a free loopback port, in its own process group.
 * `stop()` ends that group and nothing else.
 */
export async function startLocalRelay({ relayBinary, port: wanted, timeoutMs = 10_000 }) {
  // A port given: the relay comes back where the apps knew it.
  const port = wanted ?? (await freePort());
  const child = spawn(relayBinary, [], {
    detached: true,
    stdio: ["ignore", "ignore", "inherit"],
    env: { ...process.env, DURE_RELAY_ADDRESS: "127.0.0.1", DURE_RELAY_PORT: String(port) },
  });
  const group = child.pid;
  const stop = () => {
    try {
      process.kill(-group, "SIGTERM");
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  };
  if (!(await accepting(port, Date.now() + timeoutMs))) {
    stop();
    throw new Error(`the relay did not listen on 127.0.0.1:${port}`);
  }
  return { endpoint: `127.0.0.1:${port}`, pid: group, stop };
}

/**
 * Run one script through the scripted phone: each step a request in its wire
 * form (`{"kind": "catalog"}`) and how many answer frames to read, the file it
 * sends or the terminal it opens (`phone_script.rs`). Returns one result per
 * step: `{kind, ack, frames}`, `{kind, text}` of a terminal, or with `error`.
 */
export function runPhoneScript({ phoneBinary, relay, identity, token, steps, timeoutMs = 60_000 }) {
  const script = {
    relay,
    serverId: identity.serverId,
    fingerprint: identity.fingerprint,
    token,
    steps,
  };
  const result = spawnSync(phoneBinary, [], {
    input: JSON.stringify(script),
    encoding: "utf8",
    timeout: timeoutMs,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  const lines = result.stdout.split("\n").filter((line) => line.trim());
  if (lines.length !== steps.length) {
    throw new Error(
      `the phone answered ${lines.length} of ${steps.length} steps (exit ${result.status}): ${result.stderr.trim()}`,
    );
  }
  return lines.map((line) => JSON.parse(line));
}
