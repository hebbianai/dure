import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";
import { localBackendRoot } from "../../cli/lib/local-backend.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_VIEW_PICKS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-view-picks-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const LEAD = "qa-picks-lead";
const IOS_LEAD = "qa-picks-ios-lead";
const BATCH = Array.from({ length: 12 }, (_, index) => `qa-picks-batch-${index}`);
const AGENT_IDS = [LEAD, IOS_LEAD, "qa-picks-ios-0", "qa-picks-ios-1", ...BATCH];
const SCENES = ["none", "few", "many", "menu", "moved", "spaces"];

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`work-view-picks-${phase}`, proof, {
    timeoutMs, failedName: "work-view-picks-failed",
  });
}

const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-view-picks-${proof}`);
mkdirSync(imageDir, { recursive: true });
let windowId;
const images = [];
function capture(name) {
  windowId ??= appWindowId();
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
}

/** The agents' records on the app's local backend, which checks every move
 * against them. The app started that backend, so its store exists; the
 * probe moves nothing before its first capture is acknowledged. */
async function seedBackendAgents() {
  const database = join(localBackendRoot(), "application-state.sqlite3");
  for (let waited = 0; !existsSync(database); waited += 250) {
    assert.ok(waited < 60_000, `the local backend store ${database} did not appear`);
    await delay(250);
  }
  const store = new DatabaseSync(database);
  try {
    store.exec("PRAGMA busy_timeout = 10000");
    const now = Date.now();
    const root = join(home, "projects", "catchtype");
    store.prepare("INSERT OR IGNORE INTO projects (project_id, root_path, display_name, created_at_ms, " +
      "updated_at_ms) VALUES (?, ?, ?, ?, ?)").run("qa-picks-catchtype", root, "catchtype", now, now);
    const workspace = store.prepare("INSERT OR IGNORE INTO workspaces (workspace_id, project_id, root_path, " +
      "base_commit_sha, created_at_ms, updated_at_ms) VALUES (?, ?, ?, NULL, ?, ?)");
    const agent = store.prepare("INSERT OR IGNORE INTO agents (agent_id, workspace_id, provider_id, " +
      "display_name, created_at_ms, updated_at_ms) VALUES (?, ?, ?, ?, ?, ?)");
    for (const id of AGENT_IDS) {
      workspace.run(`workspace-${id}`, "qa-picks-catchtype", root, now, now);
      agent.run(id, `workspace-${id}`, "claude", id, now, now);
    }
  } finally {
    store.close();
  }
}

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
await receipt("ready", 600_000);
await seedBackendAgents();
const results = {};
for (const theme of ["light", "dark"]) {
  for (const scene of SCENES) {
    const phase = `${scene}-${theme}`;
    results[phase] = await receipt(phase);
    // An off-screen WKWebView window composites after the DOM settles.
    await delay(1_000);
    capture(`${phase}.png`);
    writeFileSync(join(home, `work-view-picks-captured-${phase}`), "");
  }
}

/** `dure runs parent` against this app's backend, as an agent runs it. */
function runsParent(args) {
  const result = spawnSync(process.execPath, [resolve("cli/dure.mjs"), "runs", "parent", ...args, "--json"], {
    env: process.env, encoding: "utf8", timeout: 65_000,
  });
  if (result.error) throw result.error;
  return { args, code: result.status, report: JSON.parse(result.stdout || result.stderr) };
}
await receipt("cli-ready");
const cliRuns = [
  runsParent(["corpus", "--no-parent"]),
  runsParent(["video", "biz", "--parent", "Lead the iOS pass"]),
  // The lead under a worker the menu moved under it would close a loop.
  runsParent(["Lead the Catchtype batch", "--parent", "hanyeong"]),
];
writeFileSync(join(home, "work-view-picks-cli-sent"), "");
results.cli = await receipt("cli");
await delay(1_000);
capture("cli.png");
writeFileSync(join(home, "work-view-picks-captured-cli"), "");
await receipt("done");

const picked = (facts) => facts.rows.filter((row) => row.picked).map((row) => row.key);
const row = (facts, key) => facts.rows.find((entry) => entry.key === key);
// A row at its group's top level; under an open lead a row stands a level in.
const atTopLevel = (facts, key) => facts.rows.some((entry) => entry.key === key && entry.level === 0);
const failures = [];
for (const theme of ["light", "dark"]) {
  const at = (scene) => results[`${scene}-${theme}`];
  const check = (label, test) => {
    try {
      test();
    } catch (error) {
      failures.push(`${label}-${theme}: ${error.message}`);
    }
  };
  check("theme", () => {
    for (const scene of SCENES) assert.equal(at(scene).dark, theme === "dark", scene);
  });
  check("none", () => {
    const facts = at("none");
    assert.deepEqual(picked(facts), []);
    assert.equal(facts.selected, LEAD);
    for (const key of BATCH) assert.equal(row(facts, key)?.folded, false, `${key} is in the open Idle fold`);
  });
  check("few", () => {
    const facts = at("few");
    assert.deepEqual(facts.picks.sort(), [BATCH[2], BATCH[5]].sort());
    assert.deepEqual(picked(facts).sort(), [BATCH[2], BATCH[5]].sort());
    // Two picks apart are two chips.
    for (const key of [BATCH[2], BATCH[5]]) assert.equal(row(facts, key).run, "alone", key);
    // The selection stays where it was, and reads apart from a picked row and a plain one.
    assert.equal(facts.selected, LEAD);
    const lead = row(facts, LEAD);
    const pick = row(facts, BATCH[2]);
    const plain = row(facts, BATCH[3]);
    assert.equal(lead.selected && !lead.picked, true);
    assert.notEqual(pick.background, lead.background, "a picked row reads apart from the selection");
    assert.notEqual(pick.background, plain.background, "a picked row reads apart from a plain one");
  });
  check("esc", () => {
    // Esc after Cmd-clicks reaches the list, which takes focus because WebKit gives none to a button.
    assert.equal(at("many").escapeCleared, true);
  });
  check("many", () => {
    const facts = at("many");
    assert.deepEqual(facts.picks.sort(), [...BATCH].sort());
    assert.deepEqual(picked(facts).sort(), [...BATCH].sort());
    assert.ok(BATCH.includes(facts.selected), "the plain click selected a row of the batch");
    // Twelve adjacent picks are one surface.
    const runs = facts.rows.filter((entry) => entry.picked).map((entry) => entry.run);
    assert.deepEqual(runs, ["first", ...Array(10).fill("middle"), "last"]);
  });
  check("menu", () => {
    const [menu, submenu] = at("menu").menus;
    assert.deepEqual(
      menu.entries.map(({ text, disabled }) => [text, disabled]),
      [["Move 12 agents under", false]],
      "a top-level batch has no Move to top level",
    );
    assert.equal(submenu.label, "Move 12 agents under");
    const entries = submenu.entries.map(({ role, text }) =>
      role === "separator" ? "—" : text.split(/\d/u)[0].trim());
    assert.deepEqual(entries.slice(0, 3), ["Lead the Catchtype batch", "Lead the iOS pass", "—"]);
    assert.ok(entries.includes("Read iOS UI task brief"), "a worker of another lead is offered");
    assert.ok(submenu.entries.every((entry) => entry.checked !== "true"), "no manager they all share");
  });
  check("moved", () => {
    const facts = at("moved");
    assert.deepEqual(facts.picks, []);
    for (const key of BATCH) {
      assert.deepEqual(facts.managerChoices[key], { agentId: LEAD }, key);
      assert.ok(!atTopLevel(facts, key), `${key} left the top level`);
    }
    assert.equal(row(facts, LEAD)?.managed, true, "the lead manages the batch");
  });
  check("spaces", () => {
    // Shift-click takes three adjacent rows as one surface; a Cmd-click past a gap is its own.
    assert.deepEqual(at("spaces").spaces.map((entry) => entry.run), ["first", "middle", "last", undefined, "alone"]);
  });
}
try {
  assert.deepEqual(cliRuns.map((run) => run.code), [0, 0, 2], JSON.stringify(cliRuns));
  assert.deepEqual(cliRuns[0].report.agents, [{ agentId: BATCH[10], name: "corpus", changed: true, manager: null }]);
  assert.deepEqual(cliRuns[1].report.agents.map((entry) => [entry.agentId, entry.manager?.agentId]),
    [[BATCH[4], IOS_LEAD], [BATCH[5], IOS_LEAD]]);
  assert.equal(cliRuns[2].report.error.code, "agent_manager_manager_below");
  const facts = results.cli;
  assert.deepEqual(facts.managerChoices[BATCH[10]], { topLevel: true });
  for (const key of [BATCH[4], BATCH[5]]) assert.deepEqual(facts.managerChoices[key], { agentId: IOS_LEAD }, key);
  assert.equal(facts.managerChoices[LEAD], undefined, "the refused move changed nothing");
  assert.ok(atTopLevel(facts, BATCH[10]), "corpus is back at the top level");
  for (const key of [BATCH[4], BATCH[5]]) assert.ok(!atTopLevel(facts, key), `${key} left the top level`);
} catch (error) {
  failures.push(`cli: ${error.message}`);
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, results, cliRuns };
writeFileSync(join(evidence, "work-view-picks.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-view-picks.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures, null, 2));
console.log("PASS: Cmd- and Shift-click pick Work and Spaces rows, adjacent picks draw as one surface, a picked row's menu moves all of them under the lead in one pick, in light and dark, and dure runs parent moves agents through the backend, which the app follows", { imageDir });
