// `dure secret run` (#2843): an agent runs a command that needs a password,
// key or code, and the person gives it in Dure's Work screen. The command
// gets it in one environment variable, and only the command gets it.
//
// The first run asks and ends: nothing waits for the person. Once the person
// gave it, the same command in the same folder runs with it, and what it
// prints comes back without it. The backend advertises when it spends
// the approval at release instead of waiting for a success receipt.

import { constants } from "node:os";
import { requestPastAdmission } from "./backend-admission.mjs";
import { recordedLocalBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { spawn } from "./program-launch.mjs";
import { secretFilter } from "./secret-filter.mjs";

const OPERATION = "team.personal_secret";
const CAPABILITY = "team.personal_secret.v1";
const SEND_FIRST = "agent_secret.send_first.v1";
const SEND_FIRST_UNTIL = "agent_secret.send_first_until.v1";
const RELEASE_ONCE = "agent_secret.release_once.v1";
/** The exit of a run that asked, or waits for the person: run it again. */
export const ASKED_EXIT = 75;
const BACKEND_DEADLINE_MS = 10_000;
const VARIABLE = /^[A-Za-z_][A-Za-z0-9_]{0,63}$/;

export const SECRET_HELP = `dure secret run NAME=LABEL [--] <command> [arguments...]

Runs a command with a password, key or code the person gives it, in the
environment variable NAME. Only the command gets it.

  If the person already sent a value, use its exact LABEL. The agent can
  choose the command. Otherwise the first run asks for a value.
  The person sees LABEL, the command and the folder in
  Dure's Work screen on this computer, and the run ends at once. Run the
  same command in the same folder again when their answer comes.

  Answers are for one release. When the person sends first, they can
  choose Once or allow repeated use in any command until a chosen time.
  Running again can execute the command again. Check its result first.
  The default time limit is one hour. A take-back, removal of the agent
  or a backend restart ends it sooner. Older backends allow retries
  until success.

  What the command prints comes back with the value as [NAME]. Only the
  value as it is: encoded, or printed in pieces, it passes.

  The command runs as written, without a shell, and gets the value in
  NAME only: use a variable the program reads itself, such as NPM_TOKEN
  or PGPASSWORD, or a script that reads it. Never write the value, or
  "$NAME", in its arguments: your own shell expands "$NAME" first.

Run it from the agent's own shell: its terminal pane, or the shell a Chat
agent runs its commands in. A process that has left the agent's process
tree can't use it. On Windows it isn't available yet.`;

/** What a refusal of the card's question means, by the host's reason. */
const NOT_ASKED = {
  key_in_command: "The command holds what looks like a key: take it out. The command gets the value in NAME, from the person.",
  command_too_long: "The command is over 1 KiB: put it in a script, and run the script.",
  not_one_line: "The command, its folder and LABEL are each one line, without tabs.",
  invisible_character: "The command or its folder has a character the person could not see on the card.",
  control_character: "The command or its folder has a control character.",
  too_long: "LABEL is at most 80 characters.",
  empty: "LABEL can't be empty.",
  not_a_variable_name: "NAME is letters, digits and _, and does not begin with a digit.",
  too_many_open: "Twenty questions already wait for the person: withdraw one with dure notify --withdraw SEQ first.",
};

/** What the backend refusing the run means, by its reason. */
const REFUSED = {
  settled: "This approval is no longer available. Running this again asks the person, so do that only if you still need it.",
  dure_cli_too_old_update_dure: "This dure command is too old for timed sends. Update Dure on this computer, then run it again.",
  not_the_agent: "Only the agent's own shell or a process still in its tree can run this command. A detached process that left the tree cannot use it.",
  started_before: "Dure couldn't confirm this agent's session. Restart the agent (Resume in Dure, or restart its terminal), then try again.",
  not_an_agent: "This process runs as no agent of this host's Dure backend.",
  processes_unreadable: "Dure could not read this computer's processes to tell whose shell this is: try again.",
};

/**
 * Quotes `words` as a shell reads them back: each word alone, in single
 * quotes unless it holds only characters no shell treats specially.
 */
export function commandLine(words) {
  return words
    .map((word) => (/^[A-Za-z0-9_@%+=:,./-]+$/.test(word) ? word : `'${word.replaceAll("'", "'\\''")}'`))
    .join(" ");
}

/** NAME and LABEL from `NAME=LABEL`, or why not. */
function named(word) {
  const at = word?.indexOf("=") ?? -1;
  if (at <= 0) return { usage: "Name the variable and what the person gives: NAME=LABEL, as NPM_TOKEN=\"npm token\"." };
  const name = word.slice(0, at);
  const label = word.slice(at + 1).trim();
  if (!VARIABLE.test(name)) return { usage: NOT_ASKED.not_a_variable_name };
  if (!label) return { usage: "LABEL says what the person gives: NAME=LABEL, as NPM_TOKEN=\"npm token\"." };
  return { name, label };
}

export async function runSecretCommand(args, {
  environment = process.env,
  platform = process.platform,
  loadBackend = recordedLocalBackend,
  requestBackend: requestOnce = performBackendProfileRequest,
  run = runWith,
  cwd = process.cwd(),
  stdout = (text) => process.stdout.write(text),
  stderr = (text) => process.stderr.write(text),
  pause,
} = {}) {
  const asksHelp = (word) => word === "--help" || word === "-h";
  if (asksHelp(args[0]) || args[0] === "help" || (args[0] === "run" && asksHelp(args[1]))) {
    stdout(`${SECRET_HELP}\n`);
    return 0;
  }
  if (args[0] !== "run") {
    stderr(`${SECRET_HELP}\n`);
    return 2;
  }
  // The command's own words are its own: nothing after NAME=LABEL is read
  // as an option of this one.
  const [pair, ...after] = args.slice(1);
  const command = after[0] === "--" ? after.slice(1) : after;
  const asked = named(pair);
  if (asked.usage || command.length === 0) {
    stderr(`${asked.usage ?? "Name the command to run after NAME=LABEL."}\n\n${SECRET_HELP}\n`);
    return 2;
  }
  if (platform === "win32") {
    stderr("On Windows Dure can't give an agent's command a password yet. Nothing was asked.\n");
    return 1;
  }
  const agent = callerClaim(environment);
  if (!agent) {
    stderr("dure secret run asks the person for an agent: run it from an agent's pane or the shell a Chat agent runs its commands in (macOS and Linux).\n");
    return 1;
  }
  const backend = await loadBackend();
  if (!backend?.profile?.expected?.capabilities?.includes(CAPABILITY)) {
    stderr("This host's Dure backend can't hold a secret: update Dure on this host. Nothing was asked.\n");
    return 1;
  }
  const once = backend.profile.expected.capabilities.includes(RELEASE_ONCE);
  const requiredCapabilities = once ? [CAPABILITY, RELEASE_ONCE] : [CAPABILITY];
  if (once && backend.profile.expected.capabilities.includes(SEND_FIRST)) {
    requiredCapabilities.push(SEND_FIRST);
    if (backend.profile.expected.capabilities.includes(SEND_FIRST_UNTIL)) requiredCapabilities.push(SEND_FIRST_UNTIL);
  }
  const request = (body) => requestPastAdmission(() => requestOnce(backend.profile, {
    operation: OPERATION, body: { schemaVersion: 1, ...body }, requiredCapabilities,
  }, {
    ...backend.transportOptions,
    deadlineMs: BACKEND_DEADLINE_MS,
    clearResponse: body.run !== undefined,
  }), { pause });
  const { name, label } = asked;
  const line = commandLine(command);
  let answer;
  try {
    answer = (await request({ run: { agent, name, label, command: line, folder: cwd } })).result;
  } catch (error) {
    stderr(`${refusedWords(error)}\n`);
    return 1;
  }
  if (typeof answer?.value === "string") {
    const value = Buffer.from(answer.value);
    answer.value = "";
    let exit;
    try {
      exit = await run(command, { cwd, environment, name, value, stdout, stderr });
    } finally {
      value.fill(0);
    }
    const until = answer.card?.untilMs;
    if (requiredCapabilities.includes(SEND_FIRST_UNTIL) && Number.isSafeInteger(until) && until > 0 && until <= 8.64e15) {
      stderr(`dure secret run: The person allowed repeated use of ${name} until ${new Date(until).toISOString()}, and it can end sooner.\n`);
    } else if (once) {
      stderr(`dure secret run: ${name} was released once. Run again to ask for a new approval.\n`);
    } else if (exit === 0) {
      try {
        await request({ used: { agent, ...answer.card } });
        stderr(`dure secret run: ${name} was used once and is gone.\n`);
      } catch {
        stderr(`dure secret run: ${name} was used, but Dure did not hear it; it goes within the hour.\n`);
      }
    }
    return exit;
  }
  if (answer?.asked) {
    stderr(`Asked the person for "${label}" (message ${answer.asked.seq}). `
      + "Run the same command in this folder again when their answer comes.\n");
    return ASKED_EXIT;
  }
  if (answer?.waiting?.same) {
    stderr(`Message ${answer.waiting.seq} waits for the person's answer. `
      + "Run the same command in this folder again when it comes.\n");
    return ASKED_EXIT;
  }
  if (answer?.waiting) {
    stderr(`Message ${answer.waiting.seq} already asks for ${name} for another command or folder. `
      + `Wait for the answer, or withdraw it with dure notify --withdraw ${answer.waiting.seq}.\n`);
    return 1;
  }
  stderr(`${notAskedWords(answer?.notAsked)}\n`);
  return answer?.notAsked?.notKept === "rate_limited" ? ASKED_EXIT : 1;
}

/** Why the question was not asked, in one sentence. */
function notAskedWords(receipt) {
  if (receipt?.notKept === "rate_limited") {
    return "Dure holds this agent's messages back for a moment: run the command again in a few seconds.";
  }
  const why = receipt?.refusal?.why;
  return NOT_ASKED[why] ?? `Dure did not ask the person (${why ?? receipt?.notKept ?? "unknown"}).`;
}

/** What the backend refusing means on this computer. */
function refusedWords(error) {
  const code = backendRefusalCode(error);
  const reason = error?.details?.reasonCode;
  if (code === "backend_operation_unsupported") {
    return "This host's Dure backend can't hold a secret: update Dure on this host. Nothing was asked.";
  }
  if (code === "team_refused" && reason === "not_in_a_terminal") {
    return "This computer's Dure is older than this command. Update it to use the command from a Chat agent.";
  }
  if (code === "team_refused" && REFUSED[reason]) return REFUSED[reason];
  return `Dure's backend did not answer the run (${reason ?? code ?? error?.code ?? "unknown"}). Nothing was asked.`;
}

/** How long what a command leaves running is read after the command ended. */
const AFTER_EXIT_MS = 500;

/**
 * Runs `command` with the value in `name`, its output filtered on the way
 * out, and answers its exit: a signal's as a shell does, 128 and its number.
 * What the command leaves running is read only a moment after it ends.
 */
function runWith(command, { cwd, environment, name, value, stdout, stderr }) {
  const shown = Buffer.from(`[${name}]`);
  const unstarted = (error) => {
    stderr(`dure secret run: could not start ${command[0]} (${error.code ?? "error"}).\n`);
    return 127;
  };
  return new Promise((resolve) => {
    let child;
    try {
      child = spawn(command[0], command.slice(1), {
        cwd, env: { ...environment, [name]: value.toString() }, stdio: ["inherit", "pipe", "pipe"],
      });
    } catch (error) {
      // A program not found on PATH is refused before anything starts.
      resolve(unstarted(error));
      return;
    }
    const stops = [];
    const pass = (stream, write) => {
      const filter = secretFilter(value, shown);
      let ended = false;
      const end = () => {
        if (ended) return;
        ended = true;
        write(filter.end());
      };
      stream.on("data", (chunk) => {
        if (!ended) write(filter.write(chunk));
      });
      stream.on("end", end);
      stops.push(() => {
        end();
        stream.destroy();
      });
    };
    pass(child.stdout, stdout);
    pass(child.stderr, stderr);
    let done = false;
    const finish = (exit) => {
      if (done) return;
      done = true;
      for (const stop of stops) stop();
      resolve(exit);
    };
    const exitOf = (code, signal) => code ?? 128 + (constants.signals[signal] ?? 0);
    child.on("error", (error) => finish(unstarted(error)));
    child.on("close", (code, signal) => finish(exitOf(code, signal)));
    child.on("exit", (code, signal) => setTimeout(() => finish(exitOf(code, signal)), AFTER_EXIT_MS).unref());
  });
}
