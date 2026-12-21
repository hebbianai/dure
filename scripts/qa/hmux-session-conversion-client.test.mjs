import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, expect, test } from "vitest";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function fixture({ foreignProject = false } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-conversion-client-"));
  roots.push(root);
  const home = path.join(root, "home");
  const repo = path.join(root, "repo");
  const qa = path.join(repo, "scripts", "qa");
  fs.mkdirSync(path.join(qa, "lib"), { recursive: true });
  fs.mkdirSync(home);
  fs.writeFileSync(path.join(root, "conversion-home-setup.json"), JSON.stringify({
    schema: 1, ok: true, profile: "codex-selected", sharedDirectories: [], appendFiles: [],
    project: path.join(root, foreignProject ? "foreign" : "project"),
  }));
  for (const file of ["hmux-session-conversion-client.mjs", "lib/qa-log-receipt.mjs"])
    fs.copyFileSync(fileURLToPath(new URL(file, import.meta.url)), path.join(qa, file));
  const result = spawnSync(process.execPath, [path.join(qa, "hmux-session-conversion-client.mjs")], {
    cwd: repo, encoding: "utf8", timeout: 10_000,
    env: { PATH: process.env.PATH, HOME: home, DURE_HOME: path.join(home, ".dure"),
      DURE_QA_STATE_ROOT: root, HMUX_DISCOVERY_ROOT: path.join(root, "hmux-discovery"),
      DURE_QA_HMUX_CLI: "fixture-hmux-never-executed", DURE_HMUX_RUNTIME_BIN: "fixture-runtime-never-executed",
      HEBBIAN_QA_CODEX_BIN: "fixture-codex-never-executed", HEBBIAN_QA_CLAUDE_BIN: "fixture-claude-never-executed",
      DURE_QA_SERVER_DESCRIPTOR: path.join(root, "no-server.json") },
  });
  return { result };
}

test("refuses a foreign project receipt before any provider starts", () => {
  const f = fixture({ foreignProject: true });
  expect(f.result.status).toBe(1);
  expect(f.result.stderr).toContain("conversion home setup receipt is invalid");
});
