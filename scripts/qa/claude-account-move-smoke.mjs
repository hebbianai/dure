// A real Claude Code conversation that moves between accounts reaches a ready
// prompt with nobody answering anything (#1348).
//
// Claude Code records the login a conversation began on. Resumed under another
// login it first opens "This session belongs to another account" and waits,
// when the login has that check on. With Code Mode on in Dure it also asks,
// once per account, whether to turn it on (#4012), and no login here has said
// yes. Each step starts Claude on such a login through Dure's own launch path:
// a person's account switch, a restart and a wake on the account it was
// switched to, automatic recovery from a usage limit, `dure resume --all` once
// its Host is gone, and `dure runs resume --account`. The stand-in logins are backed
// by no account
// (scripts/qa/lib/claude-login-standin.mjs).
//
// Run with run-hmux-tests.mjs, with `claude` on PATH, DURE_QA_HMUX_BIN,
// DURE_QA_HMUX_RUNTIME and DURE_QA_CONTROL_PLANE_BIN.
import assert from "node:assert/strict";
import { claudeTerminalAgents } from "./lib/claude-terminal-agents.mjs";
import { replyClaudeLimit } from "./lib/claude-messages-reply.mjs";
import { until } from "./lib/until.mjs";

const DIALOGS = ["belongs to another account", "turn on Code Mode"];
const LIMITED = "QA_LIMITED_PROMPT";
// The marked prompt hits bo's usage limit.
const qa = await claudeTerminalAgents({
  name: "account-move", logins: ["ada", "bo", "cy"], projects: ["qa"], features: { tengu_serene_hammock: true },
  answer({ login, last, response }) {
    if (login !== "bo" || !last.includes(LIMITED)) return false;
    replyClaudeLimit(response);
    return true;
  },
});
const { ask, begin, dure, killHost, passed, ready, requests, resume, selected } = qa;

try {
  const profiles = await qa.start();
  await dure("provider-defaults", "feature", "claude", "experimental_code_mode", "on");
  const conversation = await begin();
  const agentId = await resume(conversation, "ada");
  await ready(agentId, conversation, "start on ada", ...DIALOGS);
  passed("started on its own account", { login: "ada", conversation });

  await dure("runs", "switch-account", agentId, "--account", "claude-bo", "--confirm-restart");
  await ready(agentId, conversation, "switch to bo", ...DIALOGS);
  await ask(agentId, "QA_AFTER_SWITCH", "bo");
  passed("switched by a person", { login: "bo" });

  // Claude still records ada as the owner, so every later launch on bo asks
  // again: a restart in place, and a wake of the runtime that restart left.
  await ready(agentId, conversation, "before restart", ...DIALOGS);
  const moved = await selected(agentId);
  await dure("runs", "resume", agentId, "--confirm-restart");
  await ready(agentId, conversation, "restart on bo", ...DIALOGS);
  const restarted = await selected(agentId);
  assert.notEqual(restarted.sessionId, moved.sessionId, "the restart did not replace the runtime");
  passed("restarted on the same account", { login: "bo" });
  await dure("runtime", "hibernate", agentId, "--expected-revision", String(restarted.revision));
  await dure("runs", "resume", agentId, "--confirm-restart");
  await ready(agentId, conversation, "wake on bo", ...DIALOGS);
  passed("woke on the same account", { login: "bo" });

  await dure("recovery", "put", "claude", "--enabled", "true", "--expected-revision", "0", "--idempotency-key", "qa-policy",
    "--accounts", JSON.stringify(["bo", "cy"].map((name) => ({ profile: profiles[name], name }))));
  await ask(agentId, LIMITED, "bo");
  const continued = await until(() => requests.find(({ last }) => last.includes("Dure moved this conversation")),
    "recovery sent no continuation", { timeoutMs: 120_000, intervalMs: 500 })
    .catch(async (error) => { throw new Error(`${error.message}\n${JSON.stringify(await dure("recovery", "status", agentId))}`); });
  assert.equal(continued.login, "cy");
  await ready(agentId, conversation, "recovery to cy", ...DIALOGS);
  passed("recovered from a limit", { login: "cy" });

  await killHost(agentId);
  await until(async () => (await dure("resume", "--all")).restored.some((entry) => entry.agentId === agentId),
    "dure resume --all did not restore the agent", { timeoutMs: 60_000, intervalMs: 1_000 });
  await ready(agentId, conversation, "resume --all on cy", ...DIALOGS);
  await ask(agentId, "QA_AFTER_RESTORE", "cy");
  passed("restored by dure resume --all", { login: "cy" });

  const elsewhere = await begin();
  const resumed = await resume(elsewhere, "bo");
  await ready(resumed, elsewhere, "runs resume --account bo", ...DIALOGS);
  await ask(resumed, "QA_AFTER_RESUME", "bo");
  passed("resumed on a chosen account", { login: "bo" });
} finally {
  await qa.close();
}
