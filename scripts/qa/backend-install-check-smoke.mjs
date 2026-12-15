// `dure backend install --check` against a real sshd: this checkout's CLI
// reads this machine as an SSH host through its own loopback sshd, with the
// keys a stand-in app trusts for the Host, and says whether this release
// would install there. Everything lives in one disposable folder: HOME,
// DURE_HOME, HMUX_DISCOVERY_ROOT, the sshd and its keys, and the HOME the
// sshd gives the login (`SetEnv`), so the host side reads nothing of yours.
//
// On macOS the check refuses the Mac before it reads the release. On Linux it
// reads the release this checkout's package.json names from GitHub (only the
// package's first bytes) and says how much room the install needs. It never
// installs: the smoke fails if anything appears in its DURE_HOME.
//
// Needs OpenSSH's sshd at /usr/sbin/sshd and ssh-keygen; on Linux, network
// access to GitHub.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
const packageVersion = JSON.parse(
  readFileSync(new URL("../../package.json", import.meta.url), "utf8"),
).version;
const root = mkdtempSync(join(tmpdir(), "dure-install-check-qa-"));
chmodSync(root, 0o700);
const children = [];
const servers = [];

function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  assert.equal(result.status, 0, `${command} ${args.join(" ")}: ${result.stderr}`);
  return result.stdout;
}

async function freePort() {
  const server = createNetServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** Starts an sshd that owns nothing but `root`, and answers once it listens. */
async function ownedSshd() {
  const hostKey = join(root, "host_key");
  const identity = join(root, "home", ".ssh", "id_ed25519");
  mkdirSync(join(root, "home", ".ssh"), { recursive: true, mode: 0o700 });
  mkdirSync(join(root, "login-home"), { mode: 0o700 });
  run("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", hostKey]);
  run("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", identity]);
  const authorized = join(root, "authorized_keys");
  writeFileSync(authorized, readFileSync(`${identity}.pub`), { mode: 0o600 });
  const port = await freePort();
  const config = join(root, "sshd_config");
  writeFileSync(
    config,
    [
      `HostKey ${hostKey}`,
      `PidFile ${join(root, "sshd.pid")}`,
      "ListenAddress 127.0.0.1",
      `Port ${port}`,
      `AuthorizedKeysFile ${authorized}`,
      "StrictModes no",
      "PasswordAuthentication no",
      "KbdInteractiveAuthentication no",
      "UsePAM no",
      "PrintMotd no",
      `SetEnv HOME=${join(root, "login-home")}`,
      "LogLevel VERBOSE",
      "",
    ].join("\n"),
  );
  const log = [];
  const child = spawn("/usr/sbin/sshd", ["-D", "-e", "-f", config], {
    stdio: ["ignore", "ignore", "pipe"],
  });
  children.push(child);
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("sshd did not start")), 10_000);
    child.stderr.on("data", (chunk) => {
      log.push(chunk.toString("utf8"));
      if (log.join("").includes("Server listening")) {
        clearTimeout(timer);
        resolve();
      }
    });
    child.once("exit", (code) => reject(new Error(`sshd exited ${code}: ${log.join("")}`)));
  });
  const [keyType, blob] = readFileSync(`${hostKey}.pub`, "utf8").trim().split(" ");
  const fingerprint = run("ssh-keygen", ["-l", "-E", "sha256", "-f", `${hostKey}.pub`]).split(
    " ",
  )[1];
  return { port, identity, trustedKey: { keyType, blob, fingerprint }, log };
}

/** A stand-in for the app: it answers what the CLI asks of a Host. */
async function standInApp(dureHome, host, trustedKey) {
  const asked = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => {
      body += chunk;
    });
    request.on("end", () => {
      asked.push({ path: request.url, body: JSON.parse(body || "{}") });
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ ok: true, host, trust: { state: "trusted", keys: [trustedKey] } }));
    });
  });
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  writeFileSync(
    join(dureHome, "server.json"),
    JSON.stringify({
      schemaVersion: 1,
      apiVersion: 1,
      packageVersion,
      buildId: `${packageVersion}+qa`,
      port: server.address().port,
      token: "qa-control-token",
      channel: "stable",
      generation: "qa-generation",
      capabilities: ["ssh_hosts.get_v1"],
      capabilityFeatures: { "ssh_hosts.get_v1": ["trusted_keys_v1"] },
      processId: process.pid,
    }),
    { mode: 0o600 },
  );
  return asked;
}

let failure;
try {
  const home = join(root, "home");
  const dureHome = join(home, ".dure");
  mkdirSync(dureHome, { recursive: true, mode: 0o700 });
  // A placeholder default, so no backend of this computer's starts.
  writeFileSync(
    join(dureHome, "backend-profiles.json"),
    `${JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [
        {
          id: "placeholder",
          default: true,
          transport: {
            kind: "ssh",
            host: "placeholder.invalid",
            port: 22,
            user: "dure",
            endpoint: { kind: "unix_socket", path: "/nonexistent/control-plane.sock" },
          },
          auth: { kind: "ssh_agent" },
          trust: { kind: "known_hosts", reference: "known-hosts-profile:placeholder" },
          expected: {
            backendId: "dure-local",
            generation: "local-v1-00000000000000000000000000000000",
            protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
            capabilities: [],
          },
        },
      ],
    })}\n`,
    { mode: 0o600 },
  );
  const sshd = await ownedSshd();
  const host = {
    id: "ssh-qa-check",
    name: "QA",
    host: "127.0.0.1",
    port: sshd.port,
    user: userInfo().username,
    auth: "key",
    keyPath: sshd.identity,
  };
  const asked = await standInApp(dureHome, host, sshd.trustedKey);
  const before = readdirSync(dureHome).sort();

  // Asynchronous, so the stand-in app answers while the CLI waits on it.
  const result = await new Promise((resolve, reject) => {
    const child = spawn(
      process.execPath,
      [cli, "backend", "install", "qa-check", "--host", host.id, "--check", "--json"],
      {
        stdio: ["ignore", "pipe", "pipe"],
        env: {
          PATH: process.env.PATH,
          HOME: home,
          DURE_HOME: dureHome,
          HMUX_DISCOVERY_ROOT: join(root, "hmux-discovery"),
          SSH_AUTH_SOCK: join(root, "no-agent"),
        },
      },
    );
    children.push(child);
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    const timer = setTimeout(() => reject(new Error("the check took over 2 minutes")), 120_000);
    child.on("close", (status) => {
      clearTimeout(timer);
      resolve({ status, stdout, stderr });
    });
  });
  const report = JSON.parse(result.stdout);
  console.log(JSON.stringify(report, null, 2));

  assert.equal(report.kind, "dure.backend.install.check", result.stderr);
  assert.equal(report.hostId, host.id);
  assert.equal(report.release.version, packageVersion);
  // The CLI asked the app for the Host, then dialled it through the real sshd.
  assert.ok(asked.some(({ path, body }) => path === "/ssh/hosts/get" && body.hostId === host.id));
  assert.match(sshd.log.join(""), /Accepted publickey/);
  if (process.platform === "darwin") {
    assert.equal(result.status, 1);
    assert.equal(report.refusal.code, "backend_install_host_is_mac");
    assert.equal(report.space, null);
  } else {
    assert.ok(report.release.package, "names the package it would install");
    assert.ok(report.space.neededBytes > 0);
    assert.ok(report.space.freeBytes > 0);
    assert.equal(result.status, report.refusal === null ? 0 : 1);
  }
  // A check installs and writes nothing.
  assert.deepEqual(readdirSync(dureHome).sort(), before);
  assert.deepEqual(readdirSync(join(root, "login-home")), []);
  console.log(`backend install check smoke passed on ${process.platform}`);
} catch (error) {
  failure = error;
} finally {
  for (const child of children) child.kill();
  for (const server of servers) server.close();
  rmSync(root, { recursive: true, force: true });
}
if (failure) {
  console.error(failure);
  process.exit(1);
}
