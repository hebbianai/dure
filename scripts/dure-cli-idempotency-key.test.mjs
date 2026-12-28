import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));

it.each([
  ["provider-defaults", "set", "codex", "require_approvals"],
  ["runtime", "switch", "agent-worker", "chat"],
  ["recovery", "put", "codex", "--enabled", "false", "--accounts", "[]", "--expected-revision", "0"],
  ["browser", "create"],
  ["runs", "resume", "--conversation", "conversation-1", "--provider", "codex", "--new-agent"],
  ["workflow", "delegate", "--summary", "Review", "--instructions", "Review changes"],
])("%s refuses an empty or missing retry key before looking up the target", (...args) => {
  const root = mkdtempSync(join(tmpdir(), "dure-retry-"));
  try {
    for (const value of [[""], [], ["--json"]]) {
      const result = spawnSync(process.execPath, [cli, ...args, "--idempotency-key", ...value], {
        encoding: "utf8", env: { PATH: process.env.PATH, HOME: root, DURE_HOME: root,
          HMUX_DISCOVERY_ROOT: join(root, "hmux"), DURE_APP_CHANNEL: "stable" },
      });
      expect(result.status).not.toBe(0);
      expect(result.stdout + result.stderr).toContain("--idempotency-key");
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
