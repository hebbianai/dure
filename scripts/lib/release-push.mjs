// How the version step pushes a release's branch and tag (#1598). With the
// deploy key of the `release-tags` environment it pushes over SSH, which a tag
// ruleset can let through while refusing every other writer. Without the key it
// pushes with the run's own token, as before, so no release waits for the key.
import { Buffer } from "node:buffer";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

// GitHub's SSH host key, as https://api.github.com/meta lists it
// (SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU). Pinned, never fetched.
export const GITHUB_SSH_HOST_KEY =
  "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

const quoted = (value) => {
  if (value.includes("'")) throw new Error("release_push_path_invalid");
  return `'${value}'`;
};

/**
 * The remote URL and git environment for pushing to `repository`, and what
 * credential they use. `cleanup()` removes the key it wrote; call it after the
 * push, whatever happened.
 */
export function releasePushRemote({ repository, token, key, environment, temporary = os.tmpdir() }) {
  if (key) {
    const directory = fs.mkdtempSync(path.join(temporary, "dure-release-push-"));
    try {
      // Every path is checked before the key is written anywhere.
      const identity = path.join(directory, "release-tag-key");
      const knownHosts = path.join(directory, "known_hosts");
      const ssh = [
        "ssh", "-F", "/dev/null",
        "-i", quoted(identity),
        "-o", "IdentitiesOnly=yes",
        "-o", "IdentityAgent=none",
        "-o", `UserKnownHostsFile=${quoted(knownHosts)}`,
        "-o", "GlobalKnownHostsFile=/dev/null",
        "-o", "StrictHostKeyChecking=yes",
        "-o", "BatchMode=yes",
      ].join(" ");
      fs.writeFileSync(knownHosts, `${GITHUB_SSH_HOST_KEY}\n`, { mode: 0o600, flag: "wx" });
      fs.writeFileSync(identity, key.endsWith("\n") ? key : `${key}\n`, { mode: 0o600, flag: "wx" });
      const env = {
        ...environment,
        GIT_TERMINAL_PROMPT: "0",
        // Neither the machine's nor the user's git configuration takes part.
        GIT_CONFIG_NOSYSTEM: "1",
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_SSH_COMMAND: ssh,
      };
      delete env.RELEASE_TAG_KEY;
      return {
        credential: "the release-tags deploy key",
        target: `git@github.com:${repository}.git`,
        env,
        cleanup: () => fs.rmSync(directory, { recursive: true, force: true }),
      };
    } catch (error) {
      fs.rmSync(directory, { recursive: true, force: true });
      throw error;
    }
  }
  if (!token) throw new Error("release_write_token_required");
  const auth = Buffer.from(`x-access-token:${token}`).toString("base64");
  return {
    credential: "the run's token",
    target: `https://github.com/${repository}.git`,
    env: {
      ...environment,
      GIT_TERMINAL_PROMPT: "0",
      GIT_CONFIG_COUNT: "1",
      GIT_CONFIG_KEY_0: "http.https://github.com/.extraheader",
      GIT_CONFIG_VALUE_0: `AUTHORIZATION: basic ${auth}`,
    },
    cleanup: () => {},
  };
}
