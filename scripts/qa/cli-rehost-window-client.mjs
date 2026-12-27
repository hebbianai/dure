import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { restartNow } from "./lib/cli-restart-now.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// #1097: a lead Agent is rehosted twice from the CLI while the app window is
// off-screen and unfocused. Both rehosts must move the window's Agent onto
// the Session the backend published, without the window being focused.

const proof = process.env.DURE_QA_CLI_REHOST_WINDOW_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through cli-rehost-window-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const cliPath = resolve("cli/dure.mjs");
const environment = { ...process.env };
// The client is not a pane.
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const transcript = [];
function compact(text, limit) {
  try {
    const value = JSON.parse(text);
    if (value?.backend?.capabilities) delete value.backend.capabilities;
    if (value?.source?.backend?.capabilities) delete value.source.backend.capabilities;
    return JSON.stringify(value).slice(0, limit);
  } catch {
    return text.slice(0, limit);
  }
}
function record(entry) {
  transcript.push(entry);
  writeFileSync(join(evidence, "cli-rehost-window-transcript.json"), JSON.stringify(transcript, null, 2));
}
function cli(args, timeout = 240_000) {
  const result = spawnSync(process.execPath, [cliPath, ...args], {
    cwd: home, env: environment, encoding: "utf8", timeout, maxBuffer: 4 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  const stdout = compact(result.stdout, 8000);
  const stderr = compact(result.stderr, 8000);
  record({ args, code: result.status, stdout, stderr });
  assert.equal(result.status, 0, `${args.join(" ")}: ${stderr}\n${stdout}`);
  return result.stdout;
}
const json = (...args) => JSON.parse(cli([...args, "--json"]));
const mark = (name, text = "") => writeFileSync(join(home, name), text);
const receipt = (phase, timeoutMs = 300_000) =>
  waitForQaLogReceipt(`cli-rehost-window-${phase}`, proof, {
    timeoutMs, failedName: "cli-rehost-window-failed",
  });

// A cold worktree spends minutes in Vite dependency reloads: wait until the
// same page load has reported ready for 15 s.
let ready = await receipt("ready", 900_000);
for (let since = Date.now(); Date.now() - since < 15_000; ) {
  await delay(1_000);
  const latest = await receipt("ready", 900_000);
  if (latest.load !== ready.load) {
    ready = latest;
    since = Date.now();
  }
}

const repo = join(home, "projects", "app");
mkdirSync(repo, { recursive: true });
const trusted = { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true, allowedTools: [] };
const claudeState = JSON.stringify({
  hasCompletedOnboarding: true,
  autoUpdates: false,
  projects: { [repo]: trusted, [realpathSync(repo)]: trusted },
});
writeFileSync(join(home, ".claude.json"), claudeState, { mode: 0o600 });
mkdirSync(join(home, ".claude"), { recursive: true, mode: 0o700 });
writeFileSync(join(home, ".claude", ".claude.json"), claudeState, { mode: 0o600 });
const git = (...args) => execFileSync("git", args, { cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8" });
git("init", "--initial-branch=main");
git("-c", "user.name=QA", "-c", "user.email=qa@example.test", "commit", "--allow-empty", "-m", "Fixture");

const space = json("client", "space", "create", "--name", "CLI rehost", "--select").space.spaceId;
const project = json("client", "project", "add", repo, "--space-id", space, "--register-backend");
record({ project });
const projectName = project.registration?.project?.name;
assert.ok(projectName, "the app names the project");

// The lead resumes a known conversation, so a rehost can carry it over.
const conversationId = randomUUID();
const resumed = json("runs", "resume", "--conversation", conversationId, "--provider", "claude",
  "--path", repo, "--name", "lead", "--confirm-restart");
assert.equal(resumed.conversationResume?.state, "completed", `the lead resumed: ${JSON.stringify(resumed).slice(0, 2000)}`);
const leadAgentId = resumed.conversationResume.agentId;
json("runs", "open", leadAgentId, "--space", space);
mark("lead-started.json", JSON.stringify({ leadAgentId }));
const lead = await receipt("lead");
assert.equal(lead.session.sessionId, resumed.conversationResume.sessionId, "the window shows the lead's Session");
assert.equal(lead.focused, false, "the window is not focused");

const rehosts = [];
let session = lead.session;
for (const step of [1, 2]) {
  // Restart now: the new Session must not wait for the fake provider to rest.
  const result = restartNow(json("hmux", "rehost", "--name", `${projectName}/lead`).continuation, json);
  const returnedAt = Date.now();
  assert.equal(result.publication, "published", `rehost ${step} publishes the new binding`);
  const authority = result.result?.receipt?.authority?.authority;
  assert.equal(result.result?.receipt?.agentId, leadAgentId, `rehost ${step} publishes the lead`);
  const published = { sessionId: authority.binding.sessionId, workspaceId: authority.runtimeWorkspaceId };
  assert.notEqual(published.sessionId, session.sessionId, `rehost ${step} gives the lead a new Session`);
  mark(`rehosted-${step}.json`, JSON.stringify({ session: published, returnedAt }));
  const moved = await receipt(`moved-${step}`, 120_000);
  assert.deepEqual(moved.session, published, `rehost ${step}: the window follows the published Session`);
  assert.equal(moved.focused, false, `rehost ${step}: the window stayed unfocused`);
  rehosts.push({
    step,
    from: session,
    to: published,
    announcedAfterCliMs: moved.announcedAt === null ? null : moved.announcedAt - returnedAt,
    movedAfterCliMs: moved.movedAt === null ? null : moved.movedAt - returnedAt,
    movedAfterAnnouncementMs:
      moved.movedAt === null || moved.announcedAt === null ? null : moved.movedAt - moved.announcedAt,
  });
  session = published;
}
const done = await receipt("done");
writeFileSync(join(evidence, "cli-rehost-window.json"), JSON.stringify({ result: "passed", leadAgentId, rehosts, done }, null, 2));
console.log("PASS: two CLI rehosts moved the unfocused window's lead", JSON.stringify(rehosts));
