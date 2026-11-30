import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// Three leads started with `dure run --name` and one Run started without a
// name, all top-level in one project. The leads must read as their names in
// the pane headers, the Work and Spaces rows and the large window, not as
// the project folder, and the large window titles itself so in the OS too;
// the lead a person renames reads as the new name; the Run with a made-up
// name reads as it did before.

const RENAMED = "lead-search";
const RENAME = "Search lead";
const LEADS = ["lead-auth", "lead-billing", RENAMED];

const proof = process.env.DURE_QA_RUN_NAME_TITLES_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through run-name-titles-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const cliPath = resolve("cli/dure.mjs");
const environment = { ...process.env };
// The client is not a pane, so the Runs it starts are top-level.
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const transcript = [];
/** `accept` decides a nonzero exit: a Run whose fake provider stops at its
 * folder-trust prompt exits 1 with a started Run and an open pane. */
function cli(args, accept = () => false) {
  const result = spawnSync(process.execPath, [cliPath, ...args], {
    cwd: home, env: environment, encoding: "utf8", timeout: 240_000, maxBuffer: 4 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  transcript.push({ args, code: result.status, stdout: result.stdout.slice(0, 4000), stderr: result.stderr.slice(0, 2000) });
  writeFileSync(join(evidence, "run-name-titles-transcript.json"), JSON.stringify(transcript, null, 2));
  const output = result.stdout.trim() ? JSON.parse(result.stdout) : undefined;
  assert.ok(result.status === 0 || accept(output), `${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  return output;
}

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`run-name-titles-${phase}`, proof, {
    timeoutMs, failedName: "run-name-titles-failed",
  });
}

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
await receipt("ready", 900_000);

const repo = join(home, "projects", "app");
mkdirSync(repo, { recursive: true });
const git = (...args) => execFileSync("git", args, { cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8" });
git("init", "--initial-branch=main");
git("-c", "user.name=QA", "-c", "user.email=qa@example.test", "commit", "--allow-empty", "-m", "Fixture");

const space = cli(["client", "space", "create", "--name", "Leads", "--select", "--json"]).space.spaceId;
cli(["client", "project", "add", repo, "--space-id", space, "--register-backend", "--json"]);
const agentIds = {};
for (const [given, naming] of [...LEADS.map((lead) => [lead, ["--name", lead]]), ["made-up", []]]) {
  const run = cli(["run", ...naming, "--provider", "claude", "--runtime", "terminal", "--path", repo,
    "--space", space, "--no-parent", "--json", "ok"],
  (output) => output?.summary?.startupGate === "workspace_trust" && output.presentation?.state === "opened");
  agentIds[given] = run.summary.agentId;
  assert.ok(agentIds[given], `dure run ${given} reported its Agent`);
  assert.equal(run.receipt.plan.request.agentNameSupplied, given === "made-up" ? undefined : true,
    `${given}: the Run records whether it was given its name`);
}
writeFileSync(join(home, "runs-started.json"), JSON.stringify({ spaceId: space, agentIds }));

function assertTitles(phase, titles, surfaces, renamed = true) {
  for (const given of LEADS) {
    assert.equal(titles[given].nameSupplied, true, `${phase}: ${given} was given its name`);
    const title = renamed && given === RENAMED ? RENAME : given;
    for (const surface of surfaces) {
      assert.equal(titles[given][surface], title, `${phase}: ${given} reads as ${title} in ${surface}`);
    }
  }
  const madeUp = titles["made-up"];
  assert.equal(madeUp.nameSupplied, false, `${phase}: the made-up name is not a given one`);
  for (const surface of surfaces) {
    assert.notEqual(madeUp[surface], madeUp.name, `${phase}: a made-up name does not title ${surface}`);
  }
}

const titled = await receipt("titled", 360_000);
assertTitles("titled", titled.titles, ["pane", "work", "largeWindow"], false);
const renamed = await receipt("renamed");
assertTitles("renamed", renamed.titles, ["pane", "work", "largeWindow"]);

const results = { agentIds, titled, renamed };
const images = [];
let mainWindow;
for (const theme of ["light", "dark"]) {
  const phases = [["work", ["work"]], ["spaces", ["spaces"]],
    ...["lead-auth", RENAMED].map((lead) => [`large-${lead}`, ["largeWindow"]])];
  for (const [surface, surfaces] of phases) {
    const phase = `${surface}-${theme}`;
    const facts = await receipt(phase);
    assert.equal(facts.dark, theme === "dark", `${phase}: theme`);
    assertTitles(phase, facts.titles, surfaces);
    if (surface.startsWith("large-")) {
      const lead = surface.slice("large-".length);
      assert.equal(facts.nativeTitle, `Dure — ${lead === RENAMED ? RENAME : lead}`, `${phase}: the large window's OS title`);
    }
    results[phase] = facts;
    // The main window is the largest until a large window opens, larger;
    // each large window is closed before the next opens.
    mainWindow ??= appWindowId();
    const windowId = surface.startsWith("large-") ? appWindowId() : mainWindow;
    if (surface.startsWith("large-")) assert.notEqual(windowId, mainWindow, `${phase}: the large window is captured on its own`);
    captureAppWindow(windowId, join(evidence, `${phase}.png`));
    images.push(`${phase}.png`);
    writeFileSync(join(home, `captured-${phase}`), "");
  }
}

await receipt("done");
writeFileSync(join(evidence, "run-name-titles.json"), JSON.stringify({ result: "passed", results, images }, null, 2));
console.log("PASS: Runs started with dure run --name read as their names, and a renamed one as its new name, in panes, Work and Spaces rows and the large window", images);
