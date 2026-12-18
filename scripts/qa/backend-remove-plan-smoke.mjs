// `dure backend remove <ID>` against a real sshd: this checkout's CLI reads a
// server laid out as `dure backend install` leaves it, through this machine's
// own loopback sshd, and says what removing the backend would take. No backend
// runs there, so the plan refuses: on Linux because it doesn't answer, on a
// Mac because only a Linux server's backend can be removed this way.
//
// What it proves either way: the script reads the server over the profile's
// own pinned key, and nothing changes there or here. Everything lives in one
// disposable folder. Needs OpenSSH's sshd at /usr/sbin/sshd and ssh-keygen.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import {
  chmodSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { startOwnedSshd } from "./lib/owned-sshd.mjs";

const cli = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
const RELEASE = "0.2.144+0123456789abcdef";
const root = mkdtempSync(join(tmpdir(), "dure-remove-plan-qa-"));
chmodSync(root, 0o700);

/** Every path under `folder`, with its kind, mode, size and times. */
const contents = (folder) =>
  readdirSync(folder, { recursive: true }).map(String).sort().map((name) => {
    const { mode, size, mtimeMs, ctimeMs } = lstatSync(join(folder, name));
    return [name, mode, size, mtimeMs, ctimeMs];
  });

let sshd;
let failure;
try {
  const home = join(root, "home");
  const dureHome = join(home, ".dure");
  mkdirSync(dureHome, { recursive: true, mode: 0o700 });
  sshd = await startOwnedSshd(root, home);

  const server = join(root, "login-home");
  const put = (path, text) => {
    mkdirSync(dirname(join(server, path)), { recursive: true });
    writeFileSync(join(server, path), text);
  };
  put(`.local/share/hebbian-ide-cli/versions/${RELEASE}/bin/dure.mjs`, "// a release\n");
  put(".local/share/hebbian-ide-cli/launcher/dure.mjs", "// its launcher\n");
  put(".dure/runtimes/claude-code/runtime.js", "// the chat runtime\n");
  put(".claude.json", '{"mcpServers":{"dure-orchestration":{}}}\n');
  mkdirSync(join(server, ".local/bin"), { recursive: true });
  symlinkSync(
    join(server, ".local/share/hebbian-ide-cli/launcher/dure.mjs"),
    join(server, ".local/bin/dure"),
  );

  const knownHosts = join(dureHome, "qa.known_hosts");
  writeFileSync(
    knownHosts,
    `[127.0.0.1]:${sshd.port} ${sshd.trustedKey.keyType} ${sshd.trustedKey.blob}\n`,
    { mode: 0o600 },
  );
  const reference = (kind) => `${kind}:qa`;
  writeFileSync(
    join(dureHome, "backend-ssh-references.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [
        { reference: reference("known-hosts-profile"), kind: "known_hosts_file", path: knownHosts },
        { reference: reference("credential-profile"), kind: "identity_file", path: sshd.identity },
      ],
    }),
    { mode: 0o600 },
  );
  writeFileSync(
    join(dureHome, "backend-profiles.json"),
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [
        {
          id: "qa",
          default: true,
          transport: {
            kind: "ssh",
            host: "127.0.0.1",
            port: sshd.port,
            user: userInfo().username,
            endpoint: { kind: "unix_socket", path: join(server, ".dure/backend/none.sock") },
            batchMode: true,
            strictHostKeyChecking: "yes",
          },
          auth: { kind: "identity_file", reference: reference("credential-profile") },
          trust: { kind: "known_hosts", reference: reference("known-hosts-profile") },
          expected: {
            backendId: "dure-local",
            generation: `local-v1-${"0".repeat(32)}`,
            protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
            capabilities: ["backend.transport.ssh_gateway"],
          },
          deadlineMs: 10000,
        },
      ],
    }),
    { mode: 0o600 },
  );
  const before = [contents(server), contents(dureHome)];

  // Asynchronous, so the sshd's log is read while the CLI dials it.
  const result = await new Promise((resolve) => {
    execFile(
      process.execPath,
      [cli, "backend", "remove", "qa", "--json"],
      {
        timeout: 60_000,
        env: {
          PATH: process.env.PATH,
          HOME: home,
          DURE_HOME: dureHome,
          HMUX_DISCOVERY_ROOT: join(root, "hmux-discovery"),
          SSH_AUTH_SOCK: join(root, "no-agent"),
        },
      },
      (error, stdout, stderr) => resolve({ status: error ? error.code : 0, stdout, stderr }),
    );
  });
  const report = JSON.parse(result.stdout);
  console.log(JSON.stringify(report, null, 2));

  assert.equal(report.kind, "dure.backend.remove.plan", result.stderr);
  assert.match(sshd.log.join(""), /Accepted publickey/);
  assert.equal(result.status, 1);
  assert.equal(
    report.refusal.code,
    process.platform === "darwin"
      ? "backend_remove_host_unsupported"
      : "backend_remove_backend_silent",
  );
  assert.deepEqual(report.removes.releases.map(({ name }) => name), [RELEASE]);
  assert.deepEqual(report.removes.commands, ["dure"]);
  assert.deepEqual(report.removes.providerSettings, ["~/.claude.json"]);
  assert.equal(report.keeps.data.path, join(server, ".dure"));
  assert.deepEqual(report.here.profiles, ["qa"]);
  assert.deepEqual([contents(server), contents(dureHome)], before);
  console.log(`backend remove plan smoke passed on ${process.platform}`);
} catch (error) {
  failure = error;
} finally {
  sshd?.child.kill();
  rmSync(root, { recursive: true, force: true });
}
if (failure) {
  console.error(failure);
  process.exit(1);
}
