// An OpenSSH sshd of a smoke's own, on 127.0.0.1, so a smoke can dial a real
// SSH host without touching the machine's. Everything it reads and writes is
// under the smoke's disposable `root`; the login's HOME is `root/login-home`,
// so the host side reads nothing of the person's.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";

function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  assert.equal(result.status, 0, `${command} ${args.join(" ")}: ${result.stderr}`);
  return result.stdout;
}

async function freePort() {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** Starts an sshd that owns nothing but `root`, and answers once it listens:
 * its `port`, the `identity` file that logs in, its host key as the app trusts
 * one (`trustedKey`), what it logs, and the `child` the smoke stops. `home` is
 * the client's HOME, whose `.ssh` holds the identity. */
export async function startOwnedSshd(root, home = join(root, "home"), { maxAuthTries = 6 } = {}) {
  const hostKey = join(root, "host_key");
  const identity = join(home, ".ssh", "id_ed25519");
  mkdirSync(join(home, ".ssh"), { recursive: true, mode: 0o700 });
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
      `MaxAuthTries ${maxAuthTries}`,
      "PasswordAuthentication no",
      "KbdInteractiveAuthentication no",
      "UsePAM no",
      "PermitUserRC no",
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
  try {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("sshd did not start")), 10_000);
      child.once("error", (error) => {
        clearTimeout(timer);
        reject(error);
      });
      child.stderr.on("data", (chunk) => {
        log.push(chunk.toString("utf8"));
        if (log.join("").includes("Server listening")) {
          clearTimeout(timer);
          resolve();
        }
      });
      child.once("exit", (code) => reject(new Error(`sshd exited ${code}: ${log.join("")}`)));
    });
  } catch (error) {
    child.kill();
    throw error;
  }
  const [keyType, blob] = readFileSync(`${hostKey}.pub`, "utf8").trim().split(" ");
  const fingerprint = run("ssh-keygen", ["-l", "-E", "sha256", "-f", `${hostKey}.pub`]).split(" ")[1];
  return { port, identity, trustedKey: { keyType, blob, fingerprint }, log, child };
}
