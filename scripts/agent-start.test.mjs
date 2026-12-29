import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, mkdirSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, expect, it } from "vitest";
import { startPlace } from "../cli/lib/agent-start-query.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });
const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
function run(root, args, cwd = root) {
  const environment = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    !key.startsWith("DURE_") && !key.startsWith("HMUX_") && !key.startsWith("HEBBIAN_")));
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [cli, ...args], { cwd,
      env: { ...environment, HOME: root, DURE_HOME: join(root, "dure"), HMUX_DISCOVERY_ROOT: join(root, "discovery") },
      stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "", stderr = "";
    child.stdout.on("data", (data) => { stdout += data; });
    child.stderr.on("data", (data) => { stderr += data; });
    child.on("close", (status) => resolve({ status, stdout, stderr }));
  });
}

it("uses CLI start places and reserves no_project for a missing project", () => {
  // The backend uses these place kinds to distinguish a person's start from an agent's.
  const path = "/work/cedar";
  expect(startPlace({ projectId: "cedar" })).toEqual({ kind: "project", projectId: "cedar" });
  expect(startPlace({ projectPath: path, implicitProject: true })).toEqual({ kind: "current_directory", path });
  expect(startPlace({ projectPath: path, implicitProject: false })).toEqual({ kind: "registered_path", path });
  expect(startPlace({})).toEqual({ kind: "no_project" });
});

it.each(["home", "folder"])("starts from an unregistered %s through the shared operation with a backend-generated name", async (selection) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "dn-"))); roots.push(root);
  const home = join(root, "dure"); mkdirSync(home, { mode: 0o700 });
  const { profile, socketPath } = managedLocalCatalog(home, ["agent_spawn.start.v1", "agent_spawn.apply", "agent_spawn.status"], { backendId: "new-agent-fixture" });
  const cwd = selection === "home" ? root : join(root, "chosen-folder");
  if (selection === "folder") mkdirSync(cwd);
  const place = selection === "home" ? { kind: "no_project", path: join(root, "Dure/Agents/write-release-notes-01234567") }
    : { kind: "project", projectId: "folder-chosen", path: cwd };
  const prompt = "Write release notes";
  const intent = request({ idempotencyKey: "start-outside", projectId: place.projectId ?? "agent-0123456789abcdef0123456789abcdef",
    agentName: "write-release-notes", agentNameSupplied: true, worktree: { kind: "project_root" },
    executionProfile: { kind: "provider_default" }, interactionPreference: "native_cli",
    promptDigest: `sha256:${createHash("sha256").update(prompt).digest("hex")}` });
  const planned = canonicalNativeReceipt(intent);
  planned.plan.authority.projectId = intent.projectId;
  const succeeded = succeededNativeReceipt();
  succeeded.plan = planned.plan;
  succeeded.completed[0].inputs.policy = intent.worktree;
  succeeded.completed[0].evidence = { stage: "worktree", workspace_id: planned.plan.workspaceId, disposition: "adopted_existing" };
  succeeded.completed[2].inputs.prompt_digest = intent.promptDigest;
  const backend = localBackendServer(profile, ({ operation, body }) => {
    return { schemaVersion: 1, receipt: body.prepareOnly ? planned : succeeded, place,
      conversation: body.prepareOnly ? null : { conversation: "conversation-new-agent", seq: 1 } };
  });
  await listen(backend.server, socketPath);
  try {
    const args = ["run", "--provider", "codex", "--runtime", "terminal", "--no-parent", "--idempotency-key", "start-outside"];
    const result = await run(root, [...args, "--json", prompt], cwd);
    expect(result.status, result.stderr + result.stdout).toBe(0);
    const report = JSON.parse(result.stdout);
    expect(report.receipt.plan.request.agentName).toBe("write-release-notes");
    expect(report.place).toEqual(place);
    expect(result.stderr.match(/^Folder: /gm)).toHaveLength(1);
    expect(result.stderr).toContain(place.path);
    expect(backend.requests[0].body).toMatchObject({ schemaVersion: 1, idempotencyKey: "start-outside", note: prompt,
      place: { kind: "current_directory", path: cwd }, prepareOnly: true });
    expect(backend.requests[0].body.name).toBeUndefined();
    expect(backend.requests[1].body).toEqual({ ...backend.requests[0].body, prepareOnly: false });
    expect(backend.requests.map(({ operation }) => operation)).toEqual(["agent_spawn.start", "agent_spawn.start"]);
    expect(result.stdout + result.stderr).not.toContain("Works in your checkout");
    const text = await run(root, [...args, prompt], cwd);
    expect(text.status, text.stderr + text.stdout).toBe(0);
    if (selection === "folder") {
      expect(text.stdout.split("\n")).toContain(`Works in your checkout, ${cwd}. For its own: --worktree.`);
      expect((text.stdout + text.stderr).split(cwd)).toHaveLength(2);
    } else {
      expect(text.stdout + text.stderr).not.toContain("Works in your checkout");
      expect(text.stderr).toContain(`Folder: ${place.path}`);
    }
  } finally { await new Promise((resolve) => backend.server.close(resolve)); }
});

it("refuses an older backend with an update instruction before sending a launch request", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "do-"))); roots.push(root);
  const home = join(root, "dure"); mkdirSync(home, { mode: 0o700 });
  const { profile, socketPath } = managedLocalCatalog(home, ["agent_spawn.preview.v2", "agent_spawn.apply"], { backendId: "new-agent-fixture" });
  const backend = localBackendServer(profile, () => { throw new Error("an older backend must not receive a start"); });
  await listen(backend.server, socketPath);
  try {
    const result = await run(root, ["run", "--provider", "codex", "--runtime", "terminal", "--no-parent", "--json", "Write notes"]);
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stdout).error.message).toContain("Update the backend");
    expect(backend.requests).toEqual([]);
  } finally { await new Promise((resolve) => backend.server.close(resolve)); }
});
