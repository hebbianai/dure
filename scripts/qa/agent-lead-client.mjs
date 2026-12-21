import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { join, resolve } from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { restartNow } from "./lib/cli-restart-now.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// #1054: a lead Agent starts workers with `dure run`, and its Session is then
// replaced again and again. Its workers must stay under it in the Work view,
// also when their Agent records lost the Run parent the app copied when it
// presented them, as records from before the app kept parents did.

const proof = process.env.DURE_QA_AGENT_LEAD_PROOF;
const stage = process.env.DURE_QA_AGENT_LEAD_STAGE === "before" ? "before" : "after";
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through agent-lead-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const cliPath = resolve("cli/dure.mjs");
const environment = { ...process.env };
// The client is not a pane: a Run it starts records only the parent it names.
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const transcript = [];
/** Command output for the transcript, without the backend's capability list,
 * which would push the error out of the kept bytes. */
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
  writeFileSync(join(evidence, "agent-lead-transcript.json"), JSON.stringify(transcript, null, 2));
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

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`agent-lead-${phase}`, proof, {
    timeoutMs, failedName: "agent-lead-failed",
  });
}

let windowId;
function capture(name) {
  windowId ??= appWindowId();
  captureAppWindow(windowId, join(evidence, name));
  return name;
}

// A cold worktree spends minutes in Vite dependency reloads before the probe
// runs, and a reload can follow the first ready report: wait until the same
// page load has reported ready for 15 s.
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
// The person already trusted this folder in Claude Code, so a Run's first
// prompt is not held behind the trust question.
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

const space = json("client", "space", "create", "--name", "Agent lead", "--select").space.spaceId;
const project = json("client", "project", "add", repo, "--space-id", space, "--register-backend");
record({ project });
const projectName = project.registration?.project?.name;
assert.ok(projectName, "the app names the project");

const workerBrief = join(home, "worker-brief.txt");
writeFileSync(workerBrief, "ok", { mode: 0o600 });
function run(name, ...options) {
  const started = json("run", "--path", repo, "--space", space, "--name", name,
    "--provider", "claude", "--runtime", "terminal", ...options, "--prompt-file", workerBrief);
  assert.ok(started.summary?.agentId, `dure run ${name} printed no Agent: ${JSON.stringify(started).slice(0, 2000)}`);
  return started.summary;
}

// The lead resumes a known conversation, so its Host records one at launch
// and a rehost can carry it over (a plain `dure run` of the fake provider
// records none).
const conversationId = randomUUID();
const resumed = json("runs", "resume", "--conversation", conversationId, "--provider", "claude",
  "--path", repo, "--name", "lead", "--confirm-restart");
assert.equal(resumed.conversationResume?.state, "completed", `the lead resumed: ${JSON.stringify(resumed).slice(0, 2000)}`);
const lead = { agentId: resumed.conversationResume.agentId };
json("runs", "open", lead.agentId, "--space", space);
mark("lead-started.json", JSON.stringify({ leadAgentId: lead.agentId }));
const leadShown = await receipt("lead");
let session = leadShown.session;
assert.equal(session.sessionId, resumed.conversationResume.sessionId, "the window shows the Session the lead launched on");

/** The conversation the lead's Host runs, from the Host itself: a rehost
 * carries it over. (`dure ls` lists Sessions without asking their Hosts, so it
 * never shows it.) */
function hostConversation(current) {
  const args = ["--discovery-root", process.env.HMUX_DISCOVERY_ROOT, "--json", "session", "show",
    "--workspace", current.workspaceId, current.sessionId];
  const shown = JSON.parse(execFileSync(process.env.DURE_HMUX_BIN, args, {
    cwd: home, env: environment, encoding: "utf8", timeout: 60_000, maxBuffer: 4 * 1024 * 1024,
  }));
  const identity = shown.providerConversationIdentity ?? null;
  record({ args: ["hmux", ...args], conversation: identity });
  return identity?.conversation_id;
}

/** The Session the backend's published binding gives the lead. */
function publishedSession(result) {
  const authority = result?.result?.receipt?.authority?.authority;
  assert.equal(result?.result?.receipt?.agentId, lead.agentId, `the rehost publishes the lead: ${JSON.stringify(result).slice(0, 2000)}`);
  assert.ok(authority?.binding?.sessionId && authority.runtimeWorkspaceId, "the rehost publishes a binding");
  return { sessionId: authority.binding.sessionId, workspaceId: authority.runtimeWorkspaceId };
}

// The backend rehosts the lead: a new Session runs the same conversation.
// The workers must stay under the lead the backend recorded. Whether the
// window moves the lead's own binding to the new Session is #1097's, so the
// window's view is recorded, not required.
const rehosts = [];
const leadSessions = [session];
async function rehost(step) {
  assert.equal(hostConversation(session), conversationId, `before rehost ${step}: the lead's Host runs its conversation`);
  // Restart now: the new Session must not wait for the fake provider to rest.
  const result = restartNow(json("hmux", "rehost", "--name", `${projectName}/lead`).continuation, json);
  assert.equal(result.publication, "published", `rehost ${step} publishes the new binding`);
  const to = publishedSession(result);
  assert.notEqual(to.sessionId, session.sessionId, `rehost ${step} gives the lead a new Session`);
  assert.equal(hostConversation(to), conversationId, `rehost ${step}: the new Session runs the same conversation`);
  mark(`rehosted-${step}`);
  const after = await receipt(`rehosted-${step}`);
  rehosts.push({ step, from: session, to, window: after.leadSession, managers: after.managers, sources: after.sources });
  leadSessions.push(to);
  session = to;
  return after;
}
await rehost(1);

// The workers record one of the lead's Sessions as their parent. `--parent`
// reads the lead's binding from the app's Agent list, which can still name the
// Session the lead was just moved off (#1097); then the workers' parent is a
// Session the lead already left, which is the case the history serves.
const workerNames = ["login-fix", "search-index", "release-notes"];
const workers = workerNames.map((name) => run(name, "--parent", lead.agentId));
const sameSession = (a, b) => a?.sessionId === b.sessionId && a?.workspaceId === b.workspaceId;
for (const worker of workers) {
  assert.ok(leadSessions.some((known) => sameSession(worker.parent, known)),
    `${worker.agentId}: the Run records one of the lead's Sessions: ${JSON.stringify({ parent: worker.parent, leadSessions })}`);
}
const agentIds = workers.map((worker) => worker.agentId);
mark("runs-started.json", JSON.stringify({ leadAgentId: lead.agentId, agentIds }));
const nested = await receipt("nested", 360_000);
for (const id of agentIds) assert.equal(nested.managers[id], lead.agentId, `${id} nests under the lead`);

// The workers' parent Session is replaced twice, so the backend's latest
// rehost receipt no longer names it.
for (const step of [2, 3]) {
  const after = await rehost(step);
  for (const id of agentIds) assert.equal(after.managers[id], lead.agentId, `rehost ${step}: ${id} stays under the lead`);
}

// A write of the Agent list drops the workers' Run parents. With the sync,
// it records the parents it already holds again; without it, they leave.
mark("forget");
const forgotten = await receipt("forgotten");
for (const id of agentIds) {
  if (stage === "before") {
    assert.equal(forgotten.managers[id], null, `before: ${id} left the lead`);
  } else {
    assert.equal(forgotten.managers[id], lead.agentId, `${id} stays under the lead after its parent was dropped`);
    assert.equal(forgotten.runParents[id]?.leadAgentId, lead.agentId, `${id} records its Run parent again`);
  }
}
// The probe then saves the Agent list without the parents, as a list saved
// before the client kept them, and reloads: the new app session must ask the
// backend.
mark("reload");
const settled = await receipt(stage === "before" ? "roots" : "restored", 360_000);
for (const id of agentIds) {
  if (stage === "before") {
    assert.equal(settled.managers[id], null, `before: ${id} stays at the top level`);
  } else {
    assert.equal(settled.managers[id], lead.agentId, `${id} is back under the lead`);
    assert.equal(settled.runParents[id]?.leadAgentId, lead.agentId, `${id} records the lead the backend named`);
    assert.deepEqual(
      { sessionId: settled.runParents[id].sessionId, workspaceId: settled.runParents[id].workspaceId },
      workers.find((worker) => worker.agentId === id).parent,
      `${id} records the Run's own parent Session`,
    );
  }
}

const parents = Object.fromEntries(workers.map((worker) => [worker.agentId, worker.parent]));
const results = { stage, lead: lead.agentId, workers: agentIds, parents, leadSessions, rehosts, nested, forgotten, settled };
const images = [];
for (const theme of ["light", "dark"]) {
  const work = await receipt(`work-${theme}`);
  assert.equal(work.dark, theme === "dark", `work-${theme}: theme`);
  assert.equal(work.selected, lead.agentId);
  // The project group's top level; a worker under its open lead stands a level in.
  const listed = work.rows
    .filter((row) => row.section !== work.needsYouHeading && !row.folded && row.level === 0)
    .map((row) => row.key);
  assert.ok(listed.includes(lead.agentId), "Work lists the lead");
  if (stage === "before") {
    for (const id of agentIds) assert.ok(listed.includes(id), `before: ${id} is its own top-level row`);
  } else {
    for (const id of agentIds) {
      assert.ok(!listed.includes(id), `${id} sits under the lead, not beside it`);
      for (const row of work.rows.filter((entry) => entry.key === id && entry.section !== work.needsYouHeading)) {
        assert.ok(row.level >= 1, `${id} stands a level in, under the lead`);
      }
    }
    assert.deepEqual([...work.detail.managed].sort(), [...agentIds].sort(), "the lead's detail lists its workers");
  }
  results[`work-${theme}`] = work;
  images.push(capture(`agent-lead-${stage}-${theme}.png`));
  mark(`captured-work-${theme}`);
}

await receipt("done");
writeFileSync(join(evidence, "agent-lead.json"), JSON.stringify({ result: "passed", results, images }, null, 2));
console.log(`PASS (${stage}): a lead's workers ${stage === "before" ? "stay at the top level without the Run parent sync" : "return under the lead from the Run registry"} after three rehosts`, images);
