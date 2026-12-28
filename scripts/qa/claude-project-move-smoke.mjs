// A real Claude Code Terminal conversation moves to another project, and only
// when Claude runs neither it nor a copy of it in its own background (#3893).
//
// The left arrow makes such a copy, in a process that names the original
// conversation or in one Claude started earlier, which names nothing. The
// smoke presses it until it has seen both. It also moves with a plan that the
// conversation has outgrown, while Claude works, with Claude's list turned off
// and with Claude's record of its workers gone. The stand-in login is backed
// by no account (scripts/qa/lib/claude-login-standin.mjs).
//
// Run with run-hmux-tests.mjs, with `claude` 2.1.285 or later on PATH,
// DURE_QA_HMUX_BIN, DURE_QA_HMUX_RUNTIME and DURE_QA_CONTROL_PLANE_BIN.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { claudeTerminalAgents } from "./lib/claude-terminal-agents.mjs";
import { until } from "./lib/until.mjs";

const SLOW = "QA_SLOW_PROMPT";
const COPIES = 12;
const LOGIN = "ada";
/** Every process that runs; one that ended and that nothing collected yet
 * doesn't. */
const processes = () => execFileSync("ps", ["-axww", "-o", "pid=,ppid=,stat=,args="], { encoding: "utf8" }).split("\n")
  .map((line) => /^\s*(\d+)\s+(\d+)\s+([^Z\s]\S*)\s+(.*)$/.exec(line)).filter(Boolean)
  .map(([, pid, parent, , args]) => ({ pid: Number(pid), parent: Number(parent), args }));
// Before the disposable account exists, so none of these is ever its own.
const others = new Set(processes().map(({ pid }) => pid));
const qa = await claudeTerminalAgents({
  name: "project-move", logins: [LOGIN], projects: ["old", "new"],
  answer({ last, reply }) {
    if (!last.includes(SLOW)) return false;
    setTimeout(reply, 15_000);
    return true;
  },
});
const { ask, attempt, passed, press, ready, selected } = qa;
const account = qa.account(LOGIN);
const daemon = path.join(account, "daemon");
const roster = path.join(daemon, "roster.json");
const listed = async () => JSON.parse((await qa.claudeOn(LOGIN, "agents", "--json", "--all")).stdout);
const recordNames = (id) => fs.readFileSync(roster, "utf8").includes(id);
const commandLine = (pid) => execFileSync("ps", ["-ww", "-o", "args=", "-p", String(pid)], { encoding: "utf8" });

try {
  await qa.start();
  const conversation = await qa.begin();
  const agentId = await qa.resume(conversation, LOGIN);
  await ready(agentId, conversation, "start");
  const move = (...args) => attempt("runs", "move", agentId, "--project", "new", ...args);
  const planOf = ({ continuation }) => continuation.apply[continuation.apply.indexOf("--move-plan") + 1];
  const source = await selected(agentId);
  /** What a preview says once the session can be read and has settled. */
  const settled = (step, done) => {
    let read;
    return until(async () => {
      read = (await move()).projectMove;
      return done(read) ? read : undefined;
    }, step, { timeoutMs: 30_000, intervalMs: 1_000 })
      .catch((error) => { throw new Error(`${error.message}: ${JSON.stringify(read?.error ?? read?.state)}`); });
  };
  const previewed = (step) => settled(`${step}: no preview`, ({ state }) => state === "preview");
  /** The refusal of a preview, which changes nothing. */
  async function refused(step, code) {
    const { error } = await settled(`${step}: not ${code}`, (read) => read.error?.remoteCode === code);
    assert.deepEqual(await selected(agentId), source, `${step}: the runtime changed`);
    return error;
  }
  /** Presses Left until Claude starts a new live background copy, then returns
   * its settled list entry. Retrying Left handles both a slow Terminal and
   * settings reloads (such as macOS FSEvents latency after restoring
   * settings.json). */
  async function startCopy() {
    let list = await listed();
    const before = new Set(list.map(({ id }) => id));
    const isNew = ({ id, kind, state }) =>
      Boolean(id) && kind === "background" && state !== "stopped" && state !== "failed" && !before.has(id);
    await until(async () => {
      await press(agentId, "Left");
      await delay(1_500);
      list = await listed();
      return list.some(isNew);
    }, "the left arrow made no copy", { timeoutMs: 30_000 })
      .catch((error) => {
        if (error.message !== "the left arrow made no copy") throw error;
        throw new Error(`${error.message}: ${JSON.stringify(list)}`);
      });
    await delay(1_000);
    // Claude lists the Agent's own Terminal for a moment longer, and a new
    // copy's pid can appear shortly after its entry.
    return until(async () => {
      list = await listed();
      return list.find((entry) => entry.pid && isNew(entry));
    }, "the background copy reported no process ID", { timeoutMs: 10_000, intervalMs: 250 })
      .catch((error) => {
        if (error.message !== "the background copy reported no process ID") throw error;
        throw new Error(`${error.message}: ${JSON.stringify(list)}`);
      });
  }

  const first = await previewed("idle");
  assert.equal(fs.existsSync(daemon), false, "the check started Claude's background service");
  passed("previews an idle conversation, and the check starts no service");

  // The conversation goes on after the preview.
  await ask(agentId, "QA_AFTER_PREVIEW", LOGIN);
  await ready(agentId, conversation, "after the preview");
  await previewed("the turn ended");
  const stale = (await move("--move-plan", planOf(first), "--confirm-restart")).projectMove;
  assert.deepEqual([stale.state, stale.error?.remoteCode], ["refused", "agent_project_move_preview_stale"], JSON.stringify(stale));
  assert.deepEqual(await selected(agentId), source, "a stale plan changed the runtime");
  passed("refuses a plan the conversation outgrew");

  await ask(agentId, SLOW, LOGIN);
  await refused("busy", "agent_runtime_source_busy");
  await ready(agentId, conversation, "after the slow answer");
  passed("refuses a working conversation");

  // Both kinds of copy: found by the process table, and by the record alone.
  const kinds = new Map();
  for (let copy = 0; copy < COPIES && kinds.size < 2; copy += 1) {
    const made = await startCopy();
    assert.notEqual(made.sessionId, conversation);
    const named = commandLine(made.pid).includes(conversation);
    const error = await refused("a copy runs", "agent_project_move_background_session");
    // The command as the refusal gives it, in another shell.
    const [, claude, rest] = /(?:run|with) (\S+ claude) (stop [\w-]+|agents --json --all)/.exec(error.message) ?? assert.fail(error.message);
    assert.equal(rest, named ? `stop ${made.id}` : "agents --json --all", error.message);
    // Its folder tells it apart in that list.
    const folder = path.basename(made.cwd);
    if (!named) assert.ok(folder === "old" && error.message.includes(`stop the one in "${folder}" with ${claude} stop <ID>,`), error.message);
    if (!kinds.has(named) && !named) {
      // Its record gone, as if a later Claude Code kept it elsewhere.
      fs.renameSync(roster, `${roster}.kept`);
      await refused("the record is gone", "agent_project_move_provider_version_unavailable");
      fs.renameSync(`${roster}.kept`, roster);
    }
    execFileSync("/bin/sh", ["-c", `${claude} stop ${made.id}`], { env: qa.environment, cwd: qa.home });
    await until(() => !recordNames(conversation), "the record keeps a stopped copy");
    kinds.set(named, made.id);
    await previewed("the copy stopped");
    passed("refuses while a copy runs, and no longer once it stopped", { named });
    // Dure can keep a Session it could not stop safely, and then says to ask
    // again. That restart isn't what this smoke checks, so it says so and asks.
    await until(() => qa.dure("runs", "resume", agentId, "--confirm-restart").catch((error) => {
      if (!error.message.includes('"remoteCode":"agent_runtime_source_retained"')) throw error;
      passed("asks for a refused restart again");
    }), "the Agent never restarted", { timeoutMs: 60_000, intervalMs: 2_000 });
    await ready(agentId, conversation, "after the copy stopped");
    Object.assign(source, await selected(agentId));
  }
  assert.equal(kinds.size, 2, `only one kind of copy in ${COPIES}: ${JSON.stringify([...kinds.keys()])}`);

  const settings = path.join(account, "settings.json");
  const kept = fs.existsSync(settings) ? fs.readFileSync(settings, "utf8") : "{}";
  fs.writeFileSync(settings, JSON.stringify({ ...JSON.parse(kept), disableAgentView: true }));
  await refused("agent view is off", "agent_project_move_provider_version_unavailable");
  fs.writeFileSync(settings, kept);
  passed("refuses when Claude doesn't list its sessions");

  // A crash leaves Claude's record of a copy behind, with no process.
  const crashed = await startCopy();
  await refused("a copy runs again", "agent_project_move_background_session");
  // Of this disposable account only: its service, as Claude itself names it for
  // this account, and the copy's two processes, which that service started.
  const status = (await qa.claudeOn(LOGIN, "daemon", "status")).stdout;
  const service = Number(/^pid:\s+(\d+)$/m.exec(status)?.[1]);
  const before = processes();
  const host = before.find(({ pid }) => pid === crashed.pid)?.parent;
  assert.ok(service > 1 && before.find(({ pid }) => pid === host)?.parent === service,
    "this account's service didn't start the copy, so nothing was stopped");
  // A computer can run other people's Claude services: nothing is stopped
  // unless all three began after this run did.
  const own = [service, host, crashed.pid];
  const foreign = own.filter((pid) => others.has(pid));
  assert.deepEqual(foreign, [], `not this run's own, so nothing was stopped: ${foreign}`);
  for (const pid of own) process.kill(pid, "SIGKILL");
  assert.ok(recordNames(conversation), "the record lost the crashed copy at once");
  // Claude's agents screen changes as its service goes, which outdates a plan
  // before admission (`agent_project_move_preview_stale`) or between admission
  // and the stop (`agent_runtime_source_retained` with `session_not_as_planned`
  // or `host_reports_change`).
  const isOutdatedPlan = (error) =>
    error?.remoteCode === "agent_project_move_preview_stale" ||
    (error?.remoteCode === "agent_runtime_source_retained" &&
      ["session_not_as_planned", "host_reports_change"].includes(error?.keptCause));
  let lastMove;
  const moved = await until(async () => {
    const plan = await previewed("the copy's processes ended");
    const read = (await move("--move-plan", planOf(plan), "--confirm-restart")).projectMove;
    lastMove = read;
    if (!isOutdatedPlan(read.error)) return read;
    passed("re-previews an outdated move plan", {
      code: read.error.remoteCode,
      ...(read.error.keptCause ? { keptCause: read.error.keptCause } : {}),
    });
    return undefined;
  }, "every plan was outdated", { timeoutMs: 60_000, intervalMs: 1_000 })
    .catch((error) => {
      if (error.message !== "every plan was outdated") throw error;
      throw new Error(`${error.message}: ${JSON.stringify(lastMove?.error ?? lastMove?.state)}`);
    });
  assert.equal(moved.state, "completed", JSON.stringify(moved));
  await ready(agentId, conversation, "moved");
  await ask(agentId, "QA_AFTER_MOVE", LOGIN);
  const terminal = (await listed()).find(({ sessionId, kind }) => sessionId === conversation && kind === "interactive");
  assert.equal(fs.realpathSync(terminal.cwd), fs.realpathSync(qa.folders.new));
  passed("moves the same conversation to the other project, also after a crash of its copy");

  // Claude's service reads that record when it comes back. Were it to start
  // the copy again, a dead process would prove nothing.
  await qa.claudeOn(LOGIN, "--bg", "Say hi.");
  await until(() => !recordNames(conversation), "Claude's service kept the crashed copy", {
    timeoutMs: 150_000, intervalMs: 1_000 });
  assert.deepEqual(processes().filter(({ args }) => args.includes(conversation) || args.includes(crashed.sessionId))
    .map(({ pid }) => pid), [terminal.pid], "Claude's service started the crashed copy again");
  assert.ok((await listed()).filter(({ sessionId }) => sessionId === crashed.sessionId)
    .every(({ pid }) => !processes().some((one) => one.pid === pid)), "the crashed copy runs again");
  passed("Claude's service drops the crashed copy and doesn't start it again");
} finally {
  await qa.claudeOn(LOGIN, "daemon", "stop", "--any").catch(() => {});
  await qa.close();
}