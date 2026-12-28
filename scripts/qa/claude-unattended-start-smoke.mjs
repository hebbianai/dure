// A real Claude Code agent that nobody starts by hand asks no person about Code
// Mode (#4452).
//
// With Code Mode on in Dure, Claude asks once per account whether to turn it
// on. The login "ada" never answered, and "bo" said yes. On each, a new agent
// is started by another agent, by a schedule, by a script and by a person at a
// terminal. Where the account never answered, the first three go to work without
// Code Mode and the person's is asked; where it said yes, all work in Code Mode. The stand-in logins
// are backed by no account (scripts/qa/lib/claude-login-standin.mjs).
//
// Run with run-hmux-tests.mjs, with `claude` on PATH, DURE_QA_HMUX_BIN,
// DURE_QA_HMUX_RUNTIME and DURE_QA_CONTROL_PLANE_BIN.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { claudeTerminalAgents } from "./lib/claude-terminal-agents.mjs";
import { until } from "./lib/until.mjs";

const QUESTION = "turn on Code Mode";
const qa = await claudeTerminalAgents({ name: "unattended-start", logins: ["ada", "bo"], projects: ["qa"] });
const { account, dure, observe, passed, requests, selected } = qa;

/** The request that carried `prompt`, once Claude sent it. */
const worked = (prompt) => until(() => requests.find(({ last }) => last.includes(prompt)),
  `${prompt} never reached the API`, { timeoutMs: 90_000 });

const command = (login, prompt, ...options) => ["run", "--project", "qa", "--provider", "claude", "--runtime", "terminal",
  "--account", `claude-${login}`, ...options, prompt];
const run = (...start) => dure(...command(...start));

try {
  const profiles = await qa.start();
  await dure("provider-defaults", "feature", "claude", "experimental_code_mode", "on");
  const record = path.join(account("bo"), ".claude.json");
  fs.writeFileSync(record, JSON.stringify({ ...JSON.parse(fs.readFileSync(record, "utf8")),
    codeModeCaveatsAcceptedV1: true, codeModeAutoModeCaveatAcceptedV1: true }));
  const lead = (await run("bo", "QA_LEAD", "--no-parent")).receipt.plan.agentId;
  await worked("QA_LEAD");
  // As the lead's own commands name it.
  const { sessionId, workspaceId } = await selected(lead);
  const parent = ["--parent", sessionId, "--parent-workspace", workspaceId];

  for (const [login, codeMode] of [["ada", false], ["bo", true]]) {
    const child = await run(login, `QA_CHILD_${login}`, ...parent);
    assert.equal((await worked(`QA_CHILD_${login}`)).codeMode, codeMode);
    assert.deepEqual((child.hostWarnings ?? []).map(({ code }) => code), codeMode ? [] : ["code_mode_not_agreed"]);
    passed("started by an agent", { login, codeMode });

    const { referenceId: reference, credentialGeneration: generation } = profiles[login];
    await dure("schedule", "create", "--id", `nightly-${login}`, "--project", "qa", "--provider", "claude", "--cron", "0 3 1 1 *",
      "--credential-reference", reference, "--credential-generation", generation, `QA_SCHEDULE_${login}`);
    await dure("schedule", "run-once", `nightly-${login}`, "--expected-revision", "1");
    const scheduled = await worked(`QA_SCHEDULE_${login}`)
      .catch(async (error) => { throw new Error(`${error.message}\n${JSON.stringify(await dure("schedule", "runs", `nightly-${login}`))}`); });
    assert.equal(scheduled.codeMode, codeMode);
    passed("started by a schedule", { login, codeMode });

    // As from cron: no terminal, and nothing records who started it.
    const script = await run(login, `QA_SCRIPT_${login}`, "--no-parent");
    assert.equal((await worked(`QA_SCRIPT_${login}`)).codeMode, codeMode);
    assert.deepEqual((script.hostWarnings ?? []).map(({ code }) => code), codeMode ? [] : ["code_mode_not_agreed"]);
    passed("started by a script", { login, codeMode });
  }

  await qa.byPerson(...command("bo", "QA_PERSON_bo", "--no-parent"));
  assert.equal((await worked("QA_PERSON_bo")).codeMode, true);
  passed("started by a person", { login: "bo", codeMode: true });
  const asked = await qa.byPerson(...command("ada", "QA_PERSON_ada", "--no-parent"));
  await until(async () => (await observe(asked.receipt.plan.agentId)).screen.includes(QUESTION),
    "Claude did not ask the person", { timeoutMs: 60_000, intervalMs: 500 });
  assert.equal(requests.some(({ last }) => last.includes("QA_PERSON_ada")), false);
  passed("asked the person who started it", { login: "ada" });
} finally {
  await qa.close();
}
