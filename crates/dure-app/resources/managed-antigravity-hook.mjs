import { reportManagedHook } from "./managed-hook-report.mjs";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { isAbsolute } from "node:path";
import { pathToFileURL } from "node:url";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const fenceKeys = ["workspace_id", "session_id", "runner_principal", "runner_instance",
  "channel_epoch", "host_instance_id", "terminal_epoch"];
const conversationIdPattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
/** The `terminationReason`s agy (1.5.30) is known to end a turn with. */
const knownTerminations = new Set(["NO_TOOL_CALL", "ERROR", "USER_CANCELED", "MAX_INVOCATIONS"]);

/** A `terminationReason` as a diagnostic may name it: agy's identifier, never
 * other text. */
function terminationName(reason) {
  if (reason === undefined) return "none";
  return typeof reason === "string" && /^[A-Z][A-Z\d_]{0,63}$/u.test(reason) ? reason : `not a name (${typeof reason})`;
}

/** How much of a transcript's end is read: far more than the steps between
 * an artifact and the end of its turn. */
const TRANSCRIPT_TAIL_BYTES = 1024 * 1024;

function transcriptTail(transcriptPath) {
  if (!isAbsolute(transcriptPath)) throw new TypeError("the transcript's path is not absolute");
  const file = fs.openSync(transcriptPath, "r");
  try {
    const stat = fs.fstatSync(file);
    if (!stat.isFile()) throw new TypeError("the transcript is not a file");
    const tail = Buffer.alloc(Math.min(stat.size, TRANSCRIPT_TAIL_BYTES));
    const length = fs.readSync(file, tail, 0, tail.length, stat.size - tail.length);
    return tail.subarray(0, length).toString("utf8");
  } finally {
    fs.closeSync(file);
  }
}

function transcriptStep(line) {
  try {
    return JSON.parse(line);
  } catch {
    // Cut by the tail's start, or still being written.
  }
}

/** Whether the turn that ends now asks the person to approve what it wrote.
 * agy (1.6.1) tells the terminal "Approve plan" after every turn that wrote
 * an artifact, a note to keep as much as a plan (#2652), and the Host takes
 * that for a finished turn. Only the tool call says which it was, with
 * `RequestFeedback`. The transcript has one step on each line, and a turn
 * starts with the person's own step: a message, or the review they sent. */
function asksForApproval(transcriptPath) {
  for (const line of transcriptTail(transcriptPath).split("\n").reverse()) {
    const step = transcriptStep(line);
    if (step?.type === "USER_INPUT") return false;
    if (step?.tool_calls?.some((call) => call?.args?.ArtifactMetadata?.RequestFeedback === true)) return true;
  }
  return false;
}

/** What a turn that ended leaves for the person. */
function attentionAfterTurn(input, note) {
  if (input.terminationReason === "ERROR") return "error";
  try {
    return asksForApproval(input.transcriptPath) ? "approval_required" : "none";
  } catch (error) {
    note(`Dure Antigravity lifecycle: the turn's transcript could not be read (${error?.code ?? error?.name})`);
    return "none";
  }
}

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
  const fence = Object.fromEntries(fenceKeys.map((key) => [key, environment[`HMUX_${key.toUpperCase()}`]]));
  if (fenceKeys.some((key) => typeof fence[key] !== "string" || !fence[key])) return;
  if (!input || typeof input.conversationId !== "string" || !conversationIdPattern.test(input.conversationId)) return;
  // A subagent runs in the same terminal; only the root conversation is the agent's.
  if (input.rootConversationId !== undefined && input.rootConversationId !== input.conversationId) return;
  let activity = "working";
  let attention = "none";
  let completed = false;
  switch (input.hookEventName) {
    case "PreInvocation":
    case "PostToolUse":
      break;
    case "Stop":
      if (input.fullyIdle !== true) return;
      activity = "waiting";
      completed = input.terminationReason === "NO_TOOL_CALL";
      attention = attentionAfterTurn(input, note);
      if (!knownTerminations.has(input.terminationReason)) {
        note(`Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: ${terminationName(input.terminationReason)}`);
      }
      break;
    default:
      return;
  }
  return {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: {
      request_id: randomUUID(), identity_only: false, activity, attention,
      turn_completed: completed,
      ...(activity === "working" ? { working_ttl_ms: "86400000" } : {}),
      conversation_identity: { provider_id: "antigravity", conversation_id: input.conversationId },
    },
  };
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
  if (process.argv[2] === "--enroll-launch") {
    // Ctrl-C while agy starts is for agy: the inbox still opens. agy's exit
    // still ends this process (hang-up), and the attempts are bounded.
    process.on("SIGINT", () => {});
    // From the launcher, beside agy: no hook input, and none of the
    // lifecycle's output, which carries the Session's capabilities. Run by
    // hand, it says in one line when the inbox did not open.
    try {
      await enrollAntigravityLaunch(process.env);
    } catch {
      process.stderr.write("Dure Antigravity launch: this session's inbox did not open.\n");
      process.exitCode = 1;
    }
  } else {
    await reportManagedHook(runtime, normalizeAntigravityReport, "Antigravity", enrollAntigravitySession);
  }
}
