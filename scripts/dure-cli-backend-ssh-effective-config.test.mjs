import { copyFileSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { execFileSync, spawnSync } from "node:child_process";
import { expect, it, vi } from "vitest";
import { exchangeOverSshProfile } from "../cli/lib/backend-ssh-dial.mjs";
import {
  buildBackendSshArgv,
  buildSshStdinShellArgv,
  exchangeSshBackendRequest,
  failSshExchange,
} from "../cli/lib/backend-transport.mjs";
import {
  identityFileAuth,
  sshBackendProfile,
} from "./lib/dure-cli-ssh-fixture.mjs";
import { startOwnedSshd } from "./qa/lib/owned-sshd.mjs";

// The backend's gateway, and the fixed scripts `dure backend update`,
// `dure backend repin` and `profiles add` send on stdin.
const BUILDERS = { gateway: buildBackendSshArgv, script: buildSshStdinShellArgv };

it.each([
  ["ssh_agent", "gateway"],
  ["identity_file", "gateway"],
  ["ssh_agent", "script"],
  ["identity_file", "script"],
])(
  "limits effective OpenSSH trust and %s authentication to the selected authority (%s)",
  (kind, builder) => {
    const profile = sshBackendProfile({
      auth:
        kind === "identity_file" ? identityFileAuth("remote-build") : { kind },
    });
    const material = {
      knownHostsFile: "/tmp/dure-fixture-known-hosts",
      ...(kind === "identity_file"
        ? { identityFile: "/tmp/dure-fixture-identity" }
        : {}),
    };
    const argv = BUILDERS[builder](profile, material);
    // -G prints effective configuration and exits without opening a connection.
    const result = spawnSync(argv[0], ["-G", ...argv.slice(1)], {
      encoding: "utf8",
      timeout: 5000,
    });
    expect(result.error).toBeUndefined();
    expect(result.status).toBe(0);
    const values = (key) =>
      result.stdout
        .split("\n")
        .filter((line) => line.startsWith(`${key} `))
        .map((line) => line.slice(key.length + 1));
    expect(values("globalknownhostsfile")).toEqual(["/dev/null"]);
    expect(values("userknownhostsfile")).toEqual([material.knownHostsFile]);
    expect(values("identitiesonly")).toEqual([material.identityFile ? "yes" : "no"]);
    if (material.identityFile) {
      expect(values("identityfile")).toEqual([material.identityFile]);
    } else {
      // Ubuntu 22.04's OpenSSH 8.9p1 lists RSA, ECDSA, ECDSA_SK, Ed25519,
      // Ed25519_SK, XMSS and DSA. 10.0p2 drops DSA. Follow the installed ssh.
      const defaults = spawnSync("ssh", ["-G", "-F", "/dev/null", "-T", "localhost"], {
        encoding: "utf8",
      });
      expect(defaults.status).toBe(0);
      const files = defaults.stdout.split("\n")
        .filter((line) => line.startsWith("identityfile "))
        .map((line) => line.slice("identityfile ".length));
      expect(files).toContain("~/.ssh/id_ed25519");
      expect(values("identityfile")).toEqual(files);
    }
    expect(values("preferredauthentications")).toEqual(["publickey"]);
    expect(values("hostbasedauthentication")).toEqual(["no"]);
    expect(values("gssapiauthentication")).toEqual(["no"]);
    // Nothing of the caller's environment, agent or display reaches the host.
    expect(values("sendenv")).toEqual([]);
    expect(values("setenv")).toEqual([]);
    expect(values("forwardagent")).toEqual(["no"]);
    expect(values("forwardx11")).toEqual(["no"]);
    expect(values("permitlocalcommand")).toEqual(["no"]);
  },
);

// OpenSSH takes ~ from the login account, ignoring HOME. Only the lab's ssh
// sees the disposable account home provided by login_home.c, as in ssh_route.rs.
const missingLabTool = process.platform !== "linux" ? "Linux is required for the login-home fixture"
  : spawnSync("/usr/sbin/sshd", ["-V"]).error ? "Install openssh-server for the loopback SSH tests"
    : spawnSync("cc", ["--version"]).error ? "Install cc for the login-home fixture" : undefined;

it.for([
  "agent", "default", "agent then default", "neither", "locked", "refused", "unreachable", "key file", "max tries",
])("logs in through the SSH profile with %s", async (scenario, { skip }) => {
  if (missingLabTool) skip(missingLabTool);
  const root = mkdtempSync(join(tmpdir(), "dure-login-"));
  const server = await startOwnedSshd(root, root, { maxAuthTries: scenario === "max tries" ? 1 : 6 });
  try {
    // The parent reporting a refusal must not see a developer's agent either.
    vi.stubEnv("SSH_AUTH_SOCK", undefined);
    execFileSync("sh", ["crates/dure-app/backend-client/tests/support/login_home.sh", root]);
    const other = join(root, "other");
    execFileSync("/usr/bin/ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", other]);
    const { identity, port, trustedKey } = server;
    if (scenario === "agent") renameSync(identity, join(root, "agent_key"));
    if (scenario === "agent then default" || scenario === "max tries") copyFileSync(other, join(root, "agent_key"));
    if (scenario === "neither") rmSync(identity);
    if (scenario === "neither" || scenario === "agent") rmSync(identity + ".pub");
    if (scenario === "refused") writeFileSync(join(root, "authorized_keys"), "");
    if (scenario === "locked") {
      execFileSync("/usr/bin/ssh-keygen", ["-p", "-P", "", "-N", "locked", "-f", identity]);
    }
    if (scenario === "unreachable") {
      await new Promise((resolve) => {
        server.child.once("exit", resolve);
        server.child.kill();
      });
    }
    const chosen = scenario === "key file";
    const profile = sshBackendProfile({
      host: "127.0.0.1", user: userInfo().username,
      auth: chosen ? identityFileAuth("remote-build") : { kind: "ssh_agent" },
    });
    profile.transport.port = port;
    const knownHostsFile = join(root, "known_hosts");
    writeFileSync(knownHostsFile, `[127.0.0.1]:${port} ${trustedKey.keyType} ${trustedKey.blob}\n`);
    const result = await exchangeOverSshProfile(
      profile,
      { pin: () => ({ knownHostsFile, identityFile: chosen ? other : undefined, dispose() {} }) },
      (material, options) => buildSshStdinShellArgv(profile, material, options),
      Buffer.from("echo connected\n"),
      { deadlineMs: 5000, sshCommand: join(root, "login-ssh"), sshExchange: exchangeSshBackendRequest },
    );
    if (["agent", "default", "agent then default"].includes(scenario)) {
      expect(result.kind).toBe("success");
      expect(result.stdout.toString()).toBe("connected\n");
      if (scenario === "agent then default") {
        expect(/Failed publickey[\s\S]*Accepted publickey/.test(server.log.join(""))).toBe(true);
      }
    } else {
      expect(result.code).toBe(255);
      const fail = () => failSshExchange(result);
      expect(fail).toThrow(expect.objectContaining({ code: "backend_transport_ssh_failed" }));
      if (scenario === "unreachable") {
        expect(fail).toThrow(/ssh exited with status 255$/);
      } else {
        if (scenario === "max tries") expect(server.log.join("")).toContain("maximum authentication attempts");
        expect(fail).toThrow(/Key file/);
        expect(fail).toThrow(expect.objectContaining({ details: expect.objectContaining({ login: "denied" }) }));
        expect(fail).not.toThrow(/Permission denied|\/tmp\//);
        if (chosen) {
          expect(fail).not.toThrow(/default keys/);
          expect(server.log.join("").includes("Failed publickey")).toBe(true);
        } else {
          expect(fail).toThrow(/No ssh-agent is running here/);
          expect(fail).toThrow(/start an ssh-agent.*ssh-add/);
          expect(fail).toThrow(/default keys in ~\/.ssh.*passphrase.*ssh-add/);
        }
      }
    }
  } finally {
    vi.unstubAllEnvs();
    if (server.child.exitCode === null && !server.child.signalCode) server.child.kill();
    rmSync(root, { recursive: true, force: true });
  }
});

it.each([
  [255, "loginDenied", "Permission den", "ied (publickey)."],
  [1, "loginDenied", "Permission den", "ied (publickey)."],
  [255, "serverKeyRefused", "Host key verif", "ication failed."],
  [1, "serverKeyRefused", "Host key verif", "ication failed."],
])("keeps only a split refusal from stderr on SSH exit %i: %s", async (code, refusal, before, after) => {
  const script = `process.stderr.write("/private/hidden: ${before}");
    setTimeout(() => { process.stderr.write("${after}\\n"); process.exitCode = ${code}; }, 30);`;
  const result = await exchangeSshBackendRequest([process.execPath, "-e", script], Buffer.alloc(0), {
    deadlineMs: 5000,
  });
  for (const each of ["loginDenied", "serverKeyRefused"]) {
    expect(result[each] === true).toBe(code === 255 && each === refusal);
  }
  expect(JSON.stringify(result)).not.toContain("hidden");
});
