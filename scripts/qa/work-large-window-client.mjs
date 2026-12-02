import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, cpSync, mkdirSync, statSync, writeFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { isAbsolute, join, resolve } from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

// One lead started with `dure run` into a Space other than the one shown.
// From the Work view, opening its large window for its pane and closing it
// leave the main window where it was: Work in front, the same Space active
// underneath and the lead still selected, while the pane hands its view to
// the large window and takes it back. From the Spaces deck, closing returns
// keyboard focus to the pane on its own Space and stays on another Space.
// The `before` stage expects the old behaviour (#1197): closing went to the
// lead's Space. With DURE_QA_WORK_LARGE_WINDOW_AFTER_SOURCES, a directory
// laid out like the repository, the `before` stage runs on the sources in
// the worktree, then the client copies that directory over them and reloads
// the window for the `after` stage, in the same app run.

const proof = process.env.DURE_QA_WORK_LARGE_WINDOW_PROOF;
const firstStage = process.env.DURE_QA_WORK_LARGE_WINDOW_STAGE;
const afterSources = process.env.DURE_QA_WORK_LARGE_WINDOW_AFTER_SOURCES;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-large-window-smoke.sh");
assert.ok(firstStage === "before" || firstStage === "after", `Unknown stage ${firstStage}`);
assert.ok(!afterSources || (firstStage === "before" && isAbsolute(afterSources) && statSync(afterSources).isDirectory()),
  "DURE_QA_WORK_LARGE_WINDOW_AFTER_SOURCES is an absolute directory, for a before stage");
const stages = afterSources ? ["before", "after"] : [firstStage];
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const cliPath = resolve("cli/dure.mjs");
const environment = { ...process.env };
// The client is not a pane, so the Run it starts is top-level.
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
  writeFileSync(join(evidence, "work-large-window-transcript.json"), JSON.stringify(transcript, null, 2));
  const output = result.stdout.trim() ? JSON.parse(result.stdout) : undefined;
  assert.ok(result.status === 0 || accept(output), `${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  return output;
}

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`work-large-window-${phase}`, proof, {
    timeoutMs, failedName: "work-large-window-failed",
  });
}

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
const ready = await receipt("ready", 900_000);

const repo = join(home, "projects", "app");
mkdirSync(repo, { recursive: true });
const git = (...args) => execFileSync("git", args, { cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8" });
git("init", "--initial-branch=main");
git("-c", "user.name=QA", "-c", "user.email=qa@example.test", "commit", "--allow-empty", "-m", "Fixture");

// A Space that is not selected: the lead's pane lives out of sight.
const space = cli(["client", "space", "create", "--name", "Leads", "--json"]).space.spaceId;
assert.notEqual(space, ready.shownSpaceId, "The lead's Space is not the one shown");
cli(["client", "project", "add", repo, "--space-id", space, "--register-backend", "--json"]);
const run = cli(["run", "--name", "lead-auth", "--provider", "claude", "--runtime", "terminal", "--path", repo,
  "--space", space, "--no-parent", "--json", "ok"],
(output) => output?.summary?.startupGate === "workspace_trust" && output.presentation?.state === "opened");
const agentId = run.summary.agentId;
assert.ok(agentId, "dure run reported its Agent");
writeFileSync(join(home, "work-large-window-stage"), stages[0]);
writeFileSync(join(home, "run-started.json"), JSON.stringify({ spaceId: space, agentId, shownSpaceId: ready.shownSpaceId }));

/** Where the main window is, as the probe read it. */
const place = ({ view, activeSpaceId, selected }) => ({ view, activeSpaceId, selected });

// The isolated root is retired after a pass; the captures outlive it here.
const artifacts = join(process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa", `work-large-window-${proof}`);
mkdirSync(artifacts, { recursive: true });

const results = { stages, agentId, space };
/** Keep each phase's facts as it arrives, so a failed assertion still
 * leaves what the window did. */
function record(phase, facts) {
  results[phase] = facts;
  writeFileSync(join(artifacts, "work-large-window.partial.json"), JSON.stringify(results, null, 2));
  return facts;
}
const images = [];
let mainWindow;
const workPlace = { view: "work", activeSpaceId: ready.shownSpaceId, selected: agentId };
for (const stage of stages) {
  if (stage === "after" && afterSources) {
    // The window reloads on the stage file it reads; Vite may also reload
    // it as the sources change, so the stage is written first.
    writeFileSync(join(home, "work-large-window-stage"), stage);
    cpSync(afterSources, process.cwd(), { recursive: true });
    await delay(5_000);
    writeFileSync(join(home, "work-large-window-reload"), "");
  }
  for (const theme of ["light", "dark"]) {
    for (const phase of ["work", "opened", "closed"]) {
      const name = `${stage}-${phase}-${theme}`;
      // The after stage's first phase also waits for the window to reload.
      const facts = record(name, await receipt(name, name === "after-work-light" ? 600_000 : 300_000));
      // Capture before judging, so a failure still shows what the window did.
      // The main window is the largest: the large window opens smaller.
      mainWindow ??= appWindowId();
      captureAppWindow(mainWindow, join(evidence, `${name}.png`));
      copyFileSync(join(evidence, `${name}.png`), join(artifacts, `${name}.png`));
      images.push(`${name}.png`);
      writeFileSync(join(home, `captured-${name}`), "");
      if (phase === "work") {
        assert.deepEqual(place(facts), workPlace, `${name}: the Work view shows the lead`);
        assert.equal(facts.largeWindowHoldsPane, false, `${name}: no large window yet`);
      }
      if (phase === "opened") {
        assert.equal(facts.largeWindowHoldsPane && facts.proxyShown, true, `${name}: the pane handed its view over`);
        assert.deepEqual(place(facts), workPlace, `${name}: opening leaves the main window on Work`);
      }
      if (phase === "closed") {
        assert.equal(facts.largeWindowHoldsPane || facts.proxyShown, false, `${name}: the pane took its view back`);
        assert.deepEqual(place(facts), stage === "after" ? workPlace : { ...workPlace, view: "spaces", activeSpaceId: space },
          stage === "after" ? `${name}: closing leaves the main window on Work` : `${name}: before the fix, closing went to the lead's Space`);
      }
    }
  }

  const leadSpace = record(`${stage}-lead-space`, await receipt(`${stage}-lead-space`));
  assert.deepEqual(place(leadSpace), { view: "spaces", activeSpaceId: space, selected: agentId },
    `${stage}-lead-space: closing stays on the lead's Space`);
  assert.equal(leadSpace.focusInTerminal, true, `${stage}-lead-space: the pane has keyboard focus back`);

  const otherSpace = record(`${stage}-other-space`, await receipt(`${stage}-other-space`));
  if (stage === "after") {
    assert.deepEqual(place(otherSpace), { view: "spaces", activeSpaceId: ready.shownSpaceId, selected: agentId },
      "after-other-space: closing stays on the Space shown");
    assert.equal(otherSpace.focusInTerminal, false, "after-other-space: no pane out of sight takes keyboard focus");
  } else {
    assert.equal(otherSpace.activeSpaceId, space, "before-other-space: before the fix, closing went to the lead's Space");
  }
  await receipt(`${stage}-done`);
}

const summary = JSON.stringify({ result: "passed", results, images }, null, 2);
writeFileSync(join(evidence, "work-large-window.json"), summary);
writeFileSync(join(artifacts, "work-large-window.json"), summary);
console.log(`PASS (${stages.join(", ")}): opening and closing the lead's large window from the Work view and the Spaces deck`, images);
