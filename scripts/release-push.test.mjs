import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import { GITHUB_SSH_HOST_KEY, releasePushRemote } from "./lib/release-push.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
function temporary() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "release-push-test-"));
  roots.push(root);
  return root;
}

test("pins the SSH host key GitHub publishes", () => {
  const [host, type, blob] = GITHUB_SSH_HOST_KEY.split(" ");
  expect([host, type]).toEqual(["github.com", "ssh-ed25519"]);
  const fingerprint = createHash("sha256").update(Buffer.from(blob, "base64")).digest("base64").replace(/=+$/, "");
  expect(fingerprint).toBe("+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU");
});

test("pushes over SSH with the deploy key, trusting only GitHub's pinned host key", () => {
  const root = temporary();
  const remote = releasePushRemote({
    repository: "hebbianai/dure",
    token: "run-token",
    key: "-----BEGIN OPENSSH PRIVATE KEY-----\nfixture\n-----END OPENSSH PRIVATE KEY-----",
    environment: { PATH: "/usr/bin", RELEASE_TAG_KEY: "must not pass on" },
    temporary: root,
  });
  expect(remote.credential).toBe("the release-tags deploy key");
  expect(remote.target).toBe("git@github.com:hebbianai/dure.git");
  expect(remote.env.PATH).toBe("/usr/bin");
  expect(remote.env.GIT_CONFIG_VALUE_0).toBeUndefined();
  // Neither the machine's nor the user's git configuration takes part, and the
  // key itself is not in the push's environment.
  expect(remote.env).toMatchObject({ GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null", GIT_TERMINAL_PROMPT: "0" });
  expect(remote.env.RELEASE_TAG_KEY).toBeUndefined();
  const ssh = remote.env.GIT_SSH_COMMAND;
  for (const option of [
    "-F /dev/null",
    "-o IdentitiesOnly=yes",
    "-o IdentityAgent=none",
    "-o GlobalKnownHostsFile=/dev/null",
    "-o StrictHostKeyChecking=yes",
    "-o BatchMode=yes",
  ])
    expect(ssh).toContain(option);
  const identity = ssh.match(/-i '([^']+)'/)[1];
  const knownHosts = ssh.match(/UserKnownHostsFile='([^']+)'/)[1];
  expect(fs.readFileSync(identity, "utf8")).toBe(
    "-----BEGIN OPENSSH PRIVATE KEY-----\nfixture\n-----END OPENSSH PRIVATE KEY-----\n",
  );
  expect(fs.statSync(identity).mode & 0o777).toBe(0o600);
  expect(fs.readFileSync(knownHosts, "utf8")).toBe(`${GITHUB_SSH_HOST_KEY}\n`);
  remote.cleanup();
  expect(fs.existsSync(identity)).toBe(false);
  expect(fs.readdirSync(root)).toEqual([]);
});

test("pushes with the run's token as before when the environment has no key", () => {
  const root = temporary();
  for (const key of [undefined, ""]) {
    const remote = releasePushRemote({ repository: "hebbianai/dure", token: "run-token", key, environment: {}, temporary: root });
    expect(remote.credential).toBe("the run's token");
    expect(remote.target).toBe("https://github.com/hebbianai/dure.git");
    expect(remote.env).toMatchObject({
      GIT_TERMINAL_PROMPT: "0",
      GIT_CONFIG_COUNT: "1",
      GIT_CONFIG_KEY_0: "http.https://github.com/.extraheader",
      GIT_CONFIG_VALUE_0: `AUTHORIZATION: basic ${Buffer.from("x-access-token:run-token").toString("base64")}`,
    });
    expect(remote.env.GIT_SSH_COMMAND).toBeUndefined();
    remote.cleanup();
  }
  expect(fs.readdirSync(root)).toEqual([]);
  expect(() => releasePushRemote({ repository: "hebbianai/dure", environment: {}, temporary: root })).toThrow(
    "release_write_token_required",
  );
});

test("writes no key when a path cannot be quoted, and leaves nothing behind", () => {
  const parent = path.join(temporary(), "it's here");
  fs.mkdirSync(parent);
  expect(() =>
    releasePushRemote({ repository: "hebbianai/dure", token: "run-token", key: "fixture key", environment: {}, temporary: parent }),
  ).toThrow("release_push_path_invalid");
  expect(fs.readdirSync(parent)).toEqual([]);
});
