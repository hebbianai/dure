import { managedFence, managedStateReport, reportManagedHook, sendManagedReport } from "./managed-hook-report.mjs";
import { enrollManagedLaunch } from "./managed-orchestration-launch.mjs";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import { basename, isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";
const conversationIdPattern = /^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/iu;
/** Every Stop `terminationReason` Antigravity documents (antigravity.google/docs/hooks). */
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
 * report that can't tell, or an earlier version of this hook, frees no plan.
 * When background work (such as a scheduled timer, background command, or
 * subagent) still runs (`fullyIdle !== true`), the foreground turn has ended
 * and the prompt accepts input: unless the turn ended in an error or an open
 * plan approval, report `background_work: true` so the session reads as
 * waiting and admits messages while idle-only operations still protect the
 * running background work. */
function endOfTurn(input, note) {
  const idle = input.fullyIdle === true;
  const completed = idle && input.terminationReason === "NO_TOOL_CALL";
  if (input.terminationReason === "ERROR") return { attention: "error", turn_completed: false };
  let asked;
  try {
    asked = askedOfArtifacts(input);
  } catch (error) {
    note(`Dure Antigravity lifecycle: the turn's transcript could not be read (${error?.code ?? error?.name})`);
  }
  if (asked === "approval") return { attention: "approval_required", turn_completed: completed };
  if (!idle) return { attention: "none", turn_completed: false, background_work: true };
  return {
    attention: "none",
    turn_completed: completed,
    ...(completed && asked === "nothing" ? { turn_completion_id: randomUUID() } : {}),
  };
}

/** Whether a process holds a lock on `file`, asked without waiting. */
function isHeld(file) {
  if (process.platform === "linux") {
    const { ino } = fs.statSync(file);
    return fs.readFileSync("/proc/locks", "utf8").split("\n")
      .some((line) => /:(\d+) \d+ \S+$/u.exec(line)?.[1] === String(ino));
  }
  if (process.platform !== "darwin") return false;
  const O_SHLOCK = 0x10;
  try {
    fs.closeSync(fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK | O_SHLOCK));
    return false;
  } catch (error) {
    return error.code === "EAGAIN";
  }
}

/** What agy's locks say of the event's conversation (measured on 1.6.4).
 * - "shown": agy holds `presence/<conversation>.lock` for the conversation its
 *   terminal shows. It moves with the launch, `/new`, `/resume`, `/fork` and
 *   `/clear`.
 * - "aside": a side question (`/btw`) runs the same hooks as a conversation of
 *   its own, but gets no lock file.
 * - undefined: anything else, such as one the person left, where a turn may
 *   still end and a timer may start another. */
function placeInTerminal(input) {
  try {
    const presence = join(input.artifactDirectoryPath, "..", "..", "presence");
    const own = `${input.conversationId}.lock`;
    const locks = fs.readdirSync(presence).filter((name) => name.endsWith(".lock"));
    if (!locks.includes(own)) return locks.length > 0 ? "aside" : undefined;
    return isHeld(join(presence, own)) ? "shown" : undefined;
  } catch {
    return undefined;
  }
}

/** What an agy hook event says about the agent's turn. agy (1.5.30) sends
 * every event `conversationId` and, for a subagent, the `rootConversationId`
 * of the conversation that started it. `Stop` ends the execution loop with a
 * `terminationReason`; `fullyIdle` is false while background work it started
 * still runs, which reports `background_work: true` beside a ready prompt
 * instead of leaving the session stuck as working. A turn that ended in
 * `ERROR` is an error the Host keeps, which Dure reads beside the account's
 * usage to tell a used-up quota (#1925). A reason Dure does not know is noted
 * by its name alone, so a later version can read a quota stop from agy itself.
 * A turn that asks for an artifact's approval waits for it, until the agent's
 * next turn. A side question is no turn of the agent's and reports nothing.
 * The conversation the terminal shows names the agy process that runs this
 * hook, so the Host follows it into what the person opened there. Any other
 * names none, and the Host refuses it once it has moved on. */
export function normalizeAntigravityReport(input, environment, note = (line) => process.stderr.write(`${line}\n`)) {
  const fence = managedFence(environment);
  if (!fence) return;
  if (!input || typeof input.conversationId !== "string" || !conversationIdPattern.test(input.conversationId)) return;
  // A subagent runs in the same terminal; only the root conversation is the agent's.
  if (input.rootConversationId !== undefined && input.rootConversationId !== input.conversationId) return;
  const place = placeInTerminal(input);
  if (place === "aside") return;
  let outcome = { activity: "working", attention: "none", turn_completed: false };
  switch (input.hookEventName) {
    case "PreInvocation":
    case "PostToolUse":
      break;
    case "Stop":
      outcome = { activity: "waiting", ...endOfTurn(input, note) };
      if (!knownTerminations.has(input.terminationReason)) {
        note(`Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: ${terminationName(input.terminationReason)}`);
      }
      break;
    default:
      return;
  }
  return managedStateReport(fence, {
    request_id: randomUUID(), ...outcome,
    conversation_identity: { provider_id: "antigravity", conversation_id: input.conversationId },
  }, place === "shown" ? process.ppid : undefined);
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
  const fence = managedFence(environment);
  if (!fence || !conversationIdPattern.test(conversationId ?? "")) return;
  const home = folder || join(environment.HOME || os.homedir(), ".gemini");
  const artifactDirectoryPath = join(home, "antigravity-cli", "brain", conversationId);
  const transcriptPath = join(artifactDirectoryPath, ".system_generated", "logs", "transcript_full.jsonl");
  if (askedOfArtifacts({ transcriptPath, artifactDirectoryPath }) !== "nothing") return;
  return managedStateReport(fence, { request_id: randomUUID(), activity: "waiting", attention: "none",
    turn_completed: false, turn_completion_id: randomUUID() });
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

const wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

/** Open the Session's durable inbox the way Claude Code's session-start hook
 * does: the channel's orchestration lifecycle enrolls the Session with an
 * `antigravity` receipt, in a launch that selected one. Dure's launcher
 * starts this as it starts agy, because agy (1.5.32) fires no `SessionStart`
 * when it resumes a conversation, and a restarted agent must take tracked
 * messages before anyone types to it. Enrolling is idempotent, so trying
 * again, or a new conversation's `SessionStart` opening it too, changes
 * nothing. */
export async function enrollAntigravityLaunch(environment, run, waits, sleep) {
  const variable = !environment.DURE_ANTIGRAVITY_ORCHESTRATION && environment.DURE_ANTIGRAVITY_ORCHESTRATION_V2
    ? "DURE_ANTIGRAVITY_ORCHESTRATION_V2"
    : "DURE_ANTIGRAVITY_ORCHESTRATION";
  await enrollManagedLaunch(variable, environment, run, waits, sleep);
}

/** At the start of a new conversation, open the inbox again, once: a
 * conversation started inside a running agy has no launch of its own. A
 * subagent's session is the agent's own and opens nothing. */
export async function enrollAntigravitySession(input, environment, run) {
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
