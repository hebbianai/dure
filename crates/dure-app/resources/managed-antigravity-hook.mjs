import { reportManagedHook, sendManagedReport } from "./managed-hook-report.mjs";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import { basename, isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const fenceKeys = ["workspace_id", "session_id", "runner_principal", "runner_instance",
  "channel_epoch", "host_instance_id", "terminal_epoch"];
const conversationIdPattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
/** The `terminationReason`s agy (1.5.30) is known to end a turn with. */
// Every Stop `terminationReason` Antigravity documents (antigravity.google/docs/hooks).
const knownTerminations = new Set(["NO_TOOL_CALL", "MAX_INVOCATIONS", "MAX_FORCED_INVOCATIONS",
  "MAX_TOKEN_BUDGET_EXCEEDED", "ERROR", "USER_CANCELED", "TERMINAL_STEP_TYPE", "TERMINAL_CUSTOM_HOOK",
  "INJECTED_RESPONSE"]);

/** A `terminationReason` as a diagnostic may name it: agy's identifier, never
 * other text. */
function terminationName(reason) {
  if (reason === undefined) return "none";
  return typeof reason === "string" && /^[A-Z][A-Z\d_]{0,63}$/u.test(reason) ? reason : `not a name (${typeof reason})`;
}

/** How much of a transcript's end is read: a turn with much tool output fits. */
const TRANSCRIPT_TAIL_BYTES = 16 * 1024 * 1024;

/** The lines at a transcript's end, the last first, one step on each. Where
 * the tail starts in the middle of the file, an empty one stands for the rest. */
function lastLines(transcriptPath) {
  if (!isAbsolute(transcriptPath)) throw new TypeError("the transcript's path is not absolute");
  const file = fs.openSync(transcriptPath, "r");
  try {
    const stat = fs.fstatSync(file);
    if (!stat.isFile()) throw new TypeError("the transcript is not a file");
    const tail = Buffer.alloc(Math.min(stat.size, TRANSCRIPT_TAIL_BYTES));
    const length = fs.readSync(file, tail, 0, tail.length, stat.size - tail.length);
    const lines = tail.subarray(0, length).toString("utf8").split("\n").filter(Boolean).reverse();
    return tail.length < stat.size ? [...lines, ""] : lines;
  } finally {
    fs.closeSync(file);
  }
}

/** The step on a line, or undefined for one that was cut or is still being
 * written. */
function stepOn(line) {
  try {
    return JSON.parse(line) ?? undefined;
  } catch {
    return undefined;
  }
}

/** The model's last word of a turn: an answer that calls no tool. */
const endsTurn = (step) => step?.type === "PLANNER_RESPONSE" && !step.tool_calls?.length;

/** Whether a call may have written an artifact without saying what it asks:
 * it names the conversation's artifact folder, and agy counts by the path, or
 * its arguments are text, where no field can be read. */
const mayWriteArtifact = (call, folder) => call?.name !== "read_file"
  && (typeof call?.args === "string" || JSON.stringify(call?.args ?? {}).includes(folder));

/** What the turn that ends now asks of the person for the artifacts it wrote:
 * "approval" of one, "nothing" for any, or undefined when that is not known.
 * agy (1.6.1) tells the terminal "Approve plan" after every turn that wrote
 * an artifact, a note to keep as much as a plan (#2652). Only the tool calls
 * say which it was, with `RequestFeedback`.
 *
 * A turn starts with the person's own step: a message, or the review they
 * sent. One sent while the agent still worked is in the middle of its turn,
 * so a turn starts only where the one before had ended. "nothing" takes the
 * whole turn up to the model's last word, an artifact, and each one's own
 * word: anything missed could be a plan the person has not seen.
 *
 * A plan is open until the person's next message after its turn ended, as agy
 * has it: after a plain question about an open plan it reports `done`. */
function askedOfArtifacts({ transcriptPath, artifactDirectoryPath }) {
  const folder = typeof artifactDirectoryPath === "string" ? basename(artifactDirectoryPath) : "";
  const lines = lastLines(transcriptPath);
  let wrote = false;
  let known = folder !== "" && endsTurn(stepOn(lines[0]));
  let spoken = false;
  for (const [index, line] of lines.entries()) {
    const step = stepOn(line);
    if (step?.type === "USER_INPUT") {
      spoken = true;
      if (index + 1 === lines.length || endsTurn(stepOn(lines[index + 1]))) return wrote && known ? "nothing" : undefined;
      continue;
    }
    if (!step) known = false;
    for (const call of step?.tool_calls ?? []) {
      const asks = call?.args?.ArtifactMetadata?.RequestFeedback;
      // Before a message in the middle of the turn, a plan may be answered.
      if (asks === true) return spoken ? undefined : "approval";
      if (asks === false) wrote = true;
      else if (call?.args?.ArtifactMetadata || mayWriteArtifact(call, folder)) known = false;
    }
  }
  return undefined;
}

/** What a turn that ended leaves for the person. One whose artifacts ask for
 * nothing is named: the Host takes agy's "Approve plan" for that turn's end
 * only then, and for a dialog that holds the keys after any other. So a
 * report that can't tell, or an earlier version of this hook, frees no plan. */
function endOfTurn(input, note) {
  const completed = input.terminationReason === "NO_TOOL_CALL";
  if (input.terminationReason === "ERROR") return { attention: "error", turn_completed: completed };
  let asked;
  try {
    asked = askedOfArtifacts(input);
  } catch (error) {
    note(`Dure Antigravity lifecycle: the turn's transcript could not be read (${error?.code ?? error?.name})`);
  }
  return {
    attention: asked === "approval" ? "approval_required" : "none",
    turn_completed: completed,
    ...(completed && asked === "nothing" ? { turn_completion_id: randomUUID() } : {}),
  };
}

/** The Host's session this process runs in, or undefined outside one. */
function sessionFence(environment) {
  const fence = Object.fromEntries(fenceKeys.map((key) => [key, environment[`HMUX_${key.toUpperCase()}`]]));
  return fenceKeys.every((key) => typeof fence[key] === "string" && fence[key]) ? fence : undefined;
}

const stateReport = (fence, report) => ({
  schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
  report: { request_id: randomUUID(), identity_only: false, ...report },
});

/** What an agy hook event says about the agent's turn. agy (1.5.30) sends
 * every event `conversationId` and, for a subagent, the `rootConversationId`
 * of the conversation that started it. `Stop` ends the execution loop with a
 * `terminationReason`; `fullyIdle` is false while background work it started
 * still runs. A turn that ended in `ERROR` is an error the Host keeps, which
 * Dure reads beside the account's usage to tell a used-up quota (#1925). A
 * reason Dure does not know is noted by its name alone, so a later version
 * can read a quota stop from agy itself. A turn that asks for an artifact's
 * approval waits for it, until the agent's next turn. */
export function normalizeAntigravityReport(input, environment, note = (line) => process.stderr.write(`${line}\n`)) {
  const fence = sessionFence(environment);
  if (!fence) return;
  if (!input || typeof input.conversationId !== "string" || !conversationIdPattern.test(input.conversationId)) return;
  // A subagent runs in the same terminal; only the root conversation is the agent's.
  if (input.rootConversationId !== undefined && input.rootConversationId !== input.conversationId) return;
  let outcome = { activity: "working", attention: "none", turn_completed: false, working_ttl_ms: "86400000" };
  switch (input.hookEventName) {
    case "PreInvocation":
    case "PostToolUse":
      break;
    case "Stop":
      if (input.fullyIdle !== true) return;
      outcome = { activity: "waiting", ...endOfTurn(input, note) };
      if (!knownTerminations.has(input.terminationReason)) {
        note(`Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: ${terminationName(input.terminationReason)}`);
      }
      break;
    default:
      return;
  }
  return stateReport(fence, {
    ...outcome, conversation_identity: { provider_id: "antigravity", conversation_id: input.conversationId },
  });
}

/** What a launch that resumes `conversationId` reports of the turn the
 * conversation had ended with, or undefined; throws when that can't be read.
 * agy (1.6.1) says "Approve plan" again as it loads a conversation whose last
 * turn wrote an artifact, half a second after it starts, and fires no hook
 * until the next turn. So the launch names that turn, by the same rule, when
 * it asked for nothing. No turn completed in this session, and the report
 * says so: nobody waiting for one wakes. `folder` is the one the launcher has
 * agy use, or empty for its own. */
export function resumedTurnReport(conversationId, folder, environment) {
  const fence = sessionFence(environment);
  if (!fence || !conversationIdPattern.test(conversationId ?? "")) return;
  const home = folder || join(environment.HOME || os.homedir(), ".gemini");
  const artifactDirectoryPath = join(home, "antigravity-cli", "brain", conversationId);
  const transcriptPath = join(artifactDirectoryPath, ".system_generated", "logs", "transcript_full.jsonl");
  if (askedOfArtifacts({ transcriptPath, artifactDirectoryPath }) !== "nothing") return;
  return stateReport(fence, { activity: "waiting", attention: "none", turn_completed: false, turn_completion_id: randomUUID() });
}

/** When a resuming launch reports: as agy starts, and once more when a long
 * conversation has had time to load, since a status agy sends meanwhile may
 * have the Host forget the first. The Host takes one, and only before any
 * input and before agy's own hooks. */
const RESUMED_TURN_WAITS_MS = Object.freeze([0, 5_000]);

/** Report the resumed turn, until it is past. Whatever fails, a conversation
 * that can't be read or a Host that refuses the report, leaves the agent as
 * agy shows it. */
export async function reportResumedTurn(conversationId, folder, environment,
  send = (report) => sendManagedReport(runtime, report), waits = RESUMED_TURN_WAITS_MS, sleep = wait) {
  for (const ms of waits) {
    await sleep(ms);
    try {
      const report = resumedTurnReport(conversationId, folder, environment);
      if (!report) return;
      await send(report);
    } catch {
      // Its launcher discards what this process prints.
    }
  }
}

/** The orchestration commands Dure's launcher selected for this launch
 * (`dure integration launch --provider antigravity`); none outside one. */
export function antigravityOrchestrationLaunch(environment) {
  const value = environment.DURE_ANTIGRAVITY_ORCHESTRATION;
  if (typeof value !== "string" || value === "") return undefined;
  const launch = JSON.parse(value);
  const command = (entry) => typeof entry?.command === "string" && isAbsolute(entry.command)
    && Array.isArray(entry.args) && entry.args.every((argument) => typeof argument === "string");
  if (launch?.schemaVersion !== 1 || !command(launch.mcp) || !command(launch.lifecycle)) {
    throw new Error("DURE_ANTIGRAVITY_ORCHESTRATION does not name the orchestration commands");
  }
  return launch;
}

function runLifecycle(command, args, environment) {
  return new Promise((resolve, reject) => {
    execFile(command, args, { env: environment, timeout: 25_000, maxBuffer: 1024 * 1024 }, (error, _output, diagnostics) => {
      // Only the first line: the failure, never the context it carried.
      if (error) reject(new Error(String(diagnostics).trim().split("\n")[0] || error.message));
      else resolve();
    });
  });
}

/** The waits between a launch's attempts to open its inbox, 60.5 s in all;
 * with each attempt capped at 25 s, a launch gives up within about four and a
 * half minutes. A restart's new Session is bound to its agent only after its
 * launch has started, so the first attempts can come too early. */
const LAUNCH_RETRY_MS = Object.freeze([500, 1_000, 2_000, 4_000, 8_000, 15_000, 30_000]);
const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

/** Open the Session's durable inbox the way Claude Code's session-start hook
 * does: the channel's orchestration lifecycle enrolls the Session with an
 * `antigravity` receipt, in a launch that selected one. Dure's launcher
 * starts this as it starts agy, because agy (1.5.32) fires no `SessionStart`
 * when it resumes a conversation, and a restarted agent must take tracked
 * messages before anyone types to it. Enrolling is idempotent, so trying
 * again, or a new conversation's `SessionStart` opening it too, changes
 * nothing. */
export async function enrollAntigravityLaunch(environment, run = runLifecycle,
  waits = LAUNCH_RETRY_MS, sleep = wait) {
  const launch = antigravityOrchestrationLaunch(environment);
  if (!launch) return;
  for (let attempt = 0; ; attempt += 1) {
    try {
      await run(launch.lifecycle.command, launch.lifecycle.args, environment);
      return;
    } catch (error) {
      if (attempt >= waits.length) throw error;
      await sleep(waits[attempt]);
    }
  }
}

/** At the start of a new conversation, open the inbox again, once: a
 * conversation started inside a running agy has no launch of its own. A
 * subagent's session is the agent's own and opens nothing. */
export async function enrollAntigravitySession(input, environment, run = runLifecycle) {
  if (input?.hookEventName !== "SessionStart") return;
  if (input.rootConversationId !== undefined && input.rootConversationId !== input.conversationId) return;
  await enrollAntigravityLaunch(environment, run, []);
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  if (process.argv[2] === "--launched") {
    // Ctrl-C while agy starts is for agy: the inbox still opens. agy's exit
    // still ends this process (hang-up), and the attempts are bounded.
    process.on("SIGINT", () => {});
    const [conversationId, folder] = process.argv.slice(3);
    const resumed = reportResumedTurn(conversationId, folder, process.env);
    // From the launcher, beside agy: no hook input, and none of the
    // lifecycle's output, which carries the Session's capabilities. Run by
    // hand, it says in one line when the inbox did not open.
    try {
      await enrollAntigravityLaunch(process.env);
    } catch {
      process.stderr.write("Dure Antigravity launch: this session's inbox did not open.\n");
      process.exitCode = 1;
    }
    await resumed;
  } else {
    await reportManagedHook(runtime, normalizeAntigravityReport, "Antigravity", enrollAntigravitySession);
  }
}
