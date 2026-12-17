// Settings → General → Agent in the real app (#1901): the Code Mode switch
// off and on in light and dark (src/qa/launchFeatureSettings.ts), then real
// Claude terminal agents started by the app's backend. The fake provider
// stands in for Claude Code; what each launch carries is the `--settings`
// document on its command line, the one Claude Code reads its `env` from.

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { captureProbePhases } from "./lib/probe-phase-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const PREFIX = "launch-features";
const VARIABLE = "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE";
const proof = process.env.DURE_QA_LAUNCH_FEATURES_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
assert.ok(proof && evidence && process.env.DURE_QA_STATE_ROOT, "Run through launch-features-settings-smoke.sh");
const root = fs.realpathSync(process.env.DURE_QA_STATE_ROOT);
const home = fs.realpathSync(process.env.HOME);
assert.equal(home, path.join(root, "home"), "QA HOME must stay inside its state root");
assert.ok(path.basename(root).startsWith("dure-launch-features."), "QA state root is not this smoke's");

const cliPath = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
const environment = { ...process.env };
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const cli = (...args) => {
  const result = spawnSync(process.execPath, [cliPath, ...args, "--json"], {
    cwd: home, env: environment, encoding: "utf8", timeout: 180_000, maxBuffer: 4 * 1024 * 1024,
  });
  assert.equal(result.status, 0, `dure ${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  return JSON.parse(result.stdout);
};

const PHASES = ["off-light", "on-light", "off-dark", "on-dark"];
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = path.join(artifacts, `launch-features-${proof}`);
const { reports, images } = await captureProbePhases({
  prefix: PREFIX, proof, phases: PHASES, home, evidence, imageDir,
});
const failures = [];
const verify = (name, check) => {
  try {
    check();
  } catch (error) {
    failures.push(`${name}: ${error.message}`);
  }
};
for (const phase of PHASES) {
  verify(phase, () => {
    const facts = reports[phase];
    const on = phase.startsWith("on-");
    assert.equal(facts.dark, phase.endsWith("-dark"), "wrong theme");
    assert.equal(facts.checked, on, "the switch shows the other state");
    assert.deepEqual(facts.stored, on ? ["experimental_code_mode"] : [], "the backend has the other state");
    assert.equal(facts.readerVersion, 2, "the backend did not answer in version 2");
    assert.equal(facts.title, facts.labels.title, "the title is not the copy");
    assert.equal(facts.desc, facts.labels.desc, "the description is not the copy");
    assert.equal(facts.descColor, facts.tokens.muted, "the description is not in the muted colour");
    assert.ok(facts.permissionTitleLeft !== null, "no permission row to line up with");
    assert.ok(Math.abs(facts.titleLeft - facts.permissionTitleLeft) < 0.5, "the title does not line up with the permission rows");
  });
}

// A project for the agents, and the command line a launch got.
const project = path.join(root, "project");
fs.mkdirSync(project);
execFileSync("git", ["init", "--quiet", "--initial-branch=main"], { cwd: project, env: withoutLocalGitOverrides() });
fs.writeFileSync(path.join(project, "README.md"), "# QA\n");
execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "add", "."], { cwd: project, env: withoutLocalGitOverrides() });
execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "commit", "--quiet", "-m", "Fixture"], { cwd: project, env: withoutLocalGitOverrides() });
cli("projects", "register", "qa-launch", "--path", project);

/** Starts a Claude terminal agent through the backend and returns the
 * environment its one `--settings` document sets. */
async function launchedEnvironment(name) {
  const launched = cli("run", "--project", "qa-launch", "--provider", "claude", "--runtime", "terminal",
    "--name", name, "--no-parent", "--idempotency-key", `${proof}-${name}`, "ok");
  const agentId = launched.receipt?.plan?.agentId;
  assert.ok(agentId, `${name}: the Run has no Agent: ${JSON.stringify(launched)}`);
  const workspaceId = launched.summary?.workspaceId;
  const deadline = Date.now() + 120_000;
  for (;;) {
    const listed = cli("ls");
    const row = listed.sessions?.find((session) => session.workspaceId === workspaceId && session.provider?.pid);
    if (row) {
      const command = execFileSync("ps", ["-o", "command=", "-p", String(row.provider.pid)], { encoding: "utf8" });
      const words = command.trim().split(/\s+/u);
      const settings = words.indexOf("--settings");
      assert.ok(settings >= 0, `${name}: no --settings in ${command}`);
      assert.equal(words.filter((word) => word === "--settings").length, 1, `${name}: more than one --settings`);
      const document = JSON.parse(fs.readFileSync(words[settings + 1], "utf8"));
      assert.ok(document.hooks, `${name}: the settings lost Dure's hooks`);
      return { agentId, environment: document.env ?? {} };
    }
    assert.ok(Date.now() < deadline, `${name}: the agent's session never showed a provider: ${JSON.stringify(listed)}`);
    await delay(500);
  }
}

await waitForQaLogReceipt(`${PREFIX}-launch-on`, proof, { failedName: `${PREFIX}-failed` });
const started = await launchedEnvironment("code-mode-on");
verify("launch-on", () => assert.equal(started.environment[VARIABLE], "1", JSON.stringify(started.environment)));

fs.writeFileSync(path.join(home, `${PREFIX}-turn-off`), "");
await waitForQaLogReceipt(`${PREFIX}-launch-off`, proof, { failedName: `${PREFIX}-failed` });
const after = await launchedEnvironment("code-mode-off");
verify("launch-off", () => assert.equal(after.environment[VARIABLE], undefined, JSON.stringify(after.environment)));
for (const agent of [started, after]) cli("remove", agent.agentId, "--yes");

const summary = {
  result: failures.length === 0 ? "passed" : "failed",
  failures, images, reports,
  launches: { on: started.environment, off: after.environment },
};
for (const directory of [evidence, imageDir]) {
  fs.writeFileSync(path.join(directory, "launch-features.json"), JSON.stringify(summary, null, 2));
}
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: Settings → General shows Claude Code's Code Mode switch in line with the permission rows, writes it to the backend's launch defaults, and a Claude agent started while it is on carries CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 in its one settings document beside Dure's hooks, and one started after it is off does not, in light and dark", { imageDir });
