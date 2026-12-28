import { createHash, randomBytes } from "node:crypto";
import { closeSync, constants, fstatSync, openSync, readSync } from "node:fs";
import { basename, resolve } from "node:path";
import { parseArgs } from "node:util";
import { missingOptionValue } from "./option-value.mjs";
import { classifyMessageArgs, misplacedMessageOption } from "./message-arguments.mjs";
import { requestAppControl } from "./app-control-client.mjs";
import { BACKEND_ADMISSION_REFUSALS, requestPastAdmission } from "./backend-admission.mjs";
import { recordedLocalBackend } from "./backend-query-context.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { BackendTransportError, backendRefusalCode } from "./backend-transport-error.mjs";
import { TEAM_CAPABILITY } from "./channel-command.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";
import { ASK_HELP, askFromValues, withdrawQuestion } from "./notify-ask.mjs";
import { DECISIONS_HELP, decisionsOffered, decisionsReadFrom, heldWords, sendAnywayCommand } from "./notify-decisions.mjs";
import { describeNotifyReceipt } from "./notify-receipt-words.mjs";
import { REPLACES_HELP, replacesFrom, replacingProblem } from "./notify-replaces.mjs";
import { processExists } from "./process-exists.mjs";

const NOTIFY_CAPABILITY = "agent.notify_v1";
/** The backend's phone hub, which takes notices once it lists `notices.v1`
 * (crates/dure-app/control-plane/src/phone_hub/notices.rs). */
const PHONE_HUB_CAPABILITY = "phone_hub.v1";
/** What a backend answers while it does not take notices, or stays busy
 * when it is asked again: the app's path is then the one that reaches the
 * person. */
const BACKEND_STEPS_ASIDE = new Set(["backend_operation_unsupported", ...BACKEND_ADMISSION_REFUSALS]);
/** Each upload step and the notice can take the backend's full 20 s
 * REQUEST_DEADLINE. Leave time for the request and receipt in transit. */
const BACKEND_DEADLINE_MS = 30_000;
/** The backend may have kept or shown the message before the request
 * stopped or its reply was lost. Never send it again through the app. */
const BACKEND_MAY_HAVE_ACTED = new Set([
  "backend_request_deadline_exceeded",
  "backend_request_worker_failed",
  "backend_transport_timeout",
  "backend_transport_aborted",
  "backend_transport_output_limit",
  "backend_transport_malformed_response",
]);
const MAX_CODE_POINTS = 280;
/** The most an agent's message may be: one message of the person's
 *  conversation with it, where this host's backend keeps it (#2651). */
const MAX_KEPT_BYTES = 16 * 1024;
const MAX_SESSION_ID_LENGTH = 512;
/** The most files an agent's message carries, and the most bytes each may
 *  be (`MAX_ATTACHMENTS` and `MAX_FILE_BYTES` in
 *  crates/dure-app/team/src/file.rs). */
const MAX_FILES = 10;
const MAX_FILE_BYTES = 32 * 1024 * 1024;
/** The most bytes one part of an upload brings (`MAX_PART_BYTES` in
 *  crates/dure-app/team/src/file.rs). */
const UPLOAD_PART_BYTES = 128 * 1024;
/** What a backend from before files answers for an upload. */
const UPLOADS_UNKNOWN = new Set(["backend_operation_unsupported", "team_operation_unknown"]);
const NOTIFY_OPTIONS = {
  json: { type: "boolean" }, help: { type: "boolean", short: "h" }, file: { type: "string", multiple: true },
  option: { type: "string", multiple: true }, many: { type: "boolean" }, field: { type: "string", multiple: true },
  replaces: { type: "string" }, withdraw: { type: "string" }, permission: { type: "boolean" }, progress: { type: "boolean" },
  "decisions-read": { type: "string" }, otherwise: { type: "string" }, by: { type: "string" }, in: { type: "string" },
};
const NOTIFY_HELP = `dure notify [--file PATH]... [--option LABEL... [--many] | --field LABEL[=VALUE]...] [--permission]
            [--otherwise TEXT (--by TIME | --in DURATION)] [--decisions-read N] [--json] [--] <message...>
dure notify --replaces SEQ --file PATH... [--json] [--] <what changed...>
dure notify --progress [--json] [--] <update...>
dure notify --withdraw SEQ [--json]

Send the person one short message through this host's Dure backend. The Dure
app shows it as a desktop notification, and paired phones get it too when
their notifications are set to All. Inside an agent's pane it is titled with
that agent and project, and clicking it opens the agent's conversation in
Work; anywhere else it is titled "Message from a command". On a
server or SSH host it reaches the person while the Dure app on their computer
runs an agent through that host's Dure backend, and it reaches their iPhones
through that computer: an agent's message, and a command's too. The receipt
and the exit code there speak for the app and for phones paired with that
host only, and the receipt says so. A phone paired with that host as well
gets a command's message from the host alone when the host answers their
computer in time, as "A command sent you a message."

An agent's message is kept: it stays in the agent's conversation with the
person in Dure until they read it, and they can answer there. It may be up to
16 KiB; the notification shows its beginning. After this computer's daily
limit, Dure bundles new messages in a Work summary at most once every 10
minutes. The receipt gives the summary time. A burst over the pace limit or
notifications turned off can still leave a message quiet. An agent's first 3 messages
after the person wrote to it answer them: this computer's limits do not hold
back their notifications (on a server, the phone part still counts against
the person's computer's limits). A message from anywhere else is shown and not
kept. The sender names itself: any process of the same OS user can send as an
agent, so a message does not prove who sent it.

The conversation shows an agent's message as Markdown, as Chat does:
headings, lists, tables, **bold**, \`code\` and links. Begin with a plain
sentence because the notification shows the beginning as written.

Give a command the person should run in a fenced code block of its own: the
exact text to paste, without \`$\`. Say why first. Put \`\`\`sh on its own
line, the command, then \`\`\`: the block gets a copy button. Short references
stay inline. Pass several lines as one argument, for example "$(cat file.md)".

--file PATH sends a file with an agent's message, up to 10 files of at most
32 MiB each. This command reads each one and sends it to this host's Dure
backend, which keeps it with the message; the person opens it there.

${REPLACES_HELP}

--progress sends a quiet interim update while answering a pending person
request: it updates the conversation's progress line in place with no desktop
or phone alert. It is not your answer, which the person still waits for. Decisions
and blockers must use plain dure notify (with --option, --field or
--permission) so they surface immediately.

${ASK_HELP}

${DECISIONS_HELP}

Words are joined with spaces. A message that is not kept is 1 to 280
characters; line breaks are kept, and other control characters, invisible
characters and characters that reorder text are refused. Each sender may send 3 at once, then 1 every 20 seconds,
and at most 30 an hour; a computer, for all its senders together, at most 6 at
once, then 1 a minute, and 100 a UTC day. Of those, 1 at once and 10 a day are
kept for an agent's questions (--option or --field): a message that asks
nothing leaves them. On a server, a question's phone part counts as any other
message on the person's computer, which passes its servers' messages on only
while fewer than 70 of its 100 for the day are used, its own included.
It passes on at most 35 messages per UTC day from each server. That server's agents
and commands share the first 25. Only its agents can use the last 10. While
256 senders have each sent within the hour, a new sender waits. A
phone takes about 100 messages a day, and 10 at once from one computer, then 1
a minute. Settings > Notifications > Messages from agents turns them off, on the
desktop and the phones.

Exit 0 when the message was kept for the person, shown, or queued for a phone;
1 when none of those (notifications off, rate limited, failed, nothing to show
it, or an app that did not say in time whether it did: "unconfirmed", which
may have shown it, so don't send it again); 2 for a usage error; 3 when a
question waits for you to read what the person decided.
--json prints the receipt: status (delivered, kept for kept with no
notification known of, not_delivered, or rate_limited with retryAfterMs), kept
(where the message is kept, or null with the reason in notKept), desktop.status
and phone.status, and summary or computerLimit when a limit of this computer
held the notification back. Put -- before a message that starts with -.
Options may follow the message before --. After --, a separate own option
following message text is refused; put options before -- or quote them inside the message.`;

/** What a command that could not be read prints after its reason: the forms,
 * not the whole help. */
const NOTIFY_FORMS = `${NOTIFY_HELP.slice(0, NOTIFY_HELP.indexOf("\n\n"))}\n\ndure notify --help has the rest.`;
/** `--to` is what an agent reaches for to write to another agent. */
const NO_TO = 'dure notify reaches the person and takes no --to. For another agent: dure send AGENT "text". Nothing was sent.';

/** The app's admission rules, checked first so a mistake is reported at
 *  once: an agent's message, which this host's backend keeps, may be longer.
 *  The backend or the app applies them again and its answer is the one that
 *  counts. */
function noticeTextProblem(text, { kept = false } = {}) {
  const characters = [...text];
  if (trimWhiteSpace(text) === "") return { reason: "empty", message: "The message is empty." };
  if (kept && Buffer.byteLength(text, "utf8") > MAX_KEPT_BYTES) {
    return { reason: "too_long", message: "The message is longer than 16 KiB." };
  }
  if (!kept && characters.length > MAX_CODE_POINTS) {
    return { reason: "too_long", message: `The message is longer than ${MAX_CODE_POINTS} characters.` };
  }
  if (characters.some((character) => character !== "\n" && /\p{Cc}/u.test(character))) {
    return { reason: "control_character", message: "The message contains a control character; only line breaks are allowed." };
  }
  if (characters.some(isUnseenCharacter)) {
    return { reason: "format_character", message: "The message contains an invisible character or one that reorders text." };
  }
  return null;
}

/** `text` without white space at either end, as Unicode and the app's Rust
 *  `trim` count it: `String.prototype.trim` also strips U+FEFF, which the app
 *  refuses, and keeps U+0085, which it counts as white space. */
function trimWhiteSpace(text) {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

/** Opens `path` with this process's own rights and checks what was
 *  opened: only a file, not empty and at most 32 MiB. A pipe or a device is
 *  opened without waiting for it, and refused. Calls `read` with the open
 *  file and its size, and returns `{ value }` or `{ problem }`. */
function withGivenFile(path, read) {
  let descriptor;
  try {
    descriptor = openSync(path, constants.O_RDONLY | (constants.O_NONBLOCK ?? 0));
  } catch {
    return { problem: `No file can be read at ${path}.` };
  }
  try {
    const found = fstatSync(descriptor);
    if (!found.isFile()) return { problem: `${path} is not a file.` };
    if (found.size === 0) return { problem: `${path} is empty.` };
    if (found.size > MAX_FILE_BYTES) return { problem: `${path} is larger than 32 MiB.` };
    return read(descriptor);
  } catch {
    return { problem: `No file can be read at ${path}.` };
  } finally {
    closeSync(descriptor);
  }
}

/** Why the files given with --file can't go with the message, or null:
 *  checked first, so a mistake is reported before anything is sent. */
function filesProblem(paths) {
  if (paths.length > MAX_FILES) return `A message carries at most ${MAX_FILES} files.`;
  for (const path of paths) {
    const checked = withGivenFile(path, () => ({}));
    if (checked.problem) return checked.problem;
  }
  return null;
}

/** The bytes of the file at `path`, read whole, as `withGivenFile` checks
 *  it: never more than 32 MiB, should it grow while it is read. */
function readGivenFile(path) {
  return withGivenFile(path, (descriptor) => {
    const chunks = [];
    let total = 0;
    const chunk = Buffer.alloc(1024 * 1024);
    for (;;) {
      const read = readSync(descriptor, chunk, 0, chunk.length, null);
      if (read === 0) break;
      total += read;
      if (total > MAX_FILE_BYTES) return { problem: `${path} is larger than 32 MiB.` };
      chunks.push(Buffer.from(chunk.subarray(0, read)));
    }
    if (total === 0) return { problem: `${path} is empty.` };
    return { value: Buffer.concat(chunks, total) };
  });
}

/** A refusal of the workspace's rules, in a few words. */
function refusalWords(refusal) {
  if (typeof refusal === "string") return refusal;
  const why = typeof refusal?.why === "string" ? `: ${refusal.why}` : "";
  return `${refusal?.refused ?? "refused"}${why}`;
}

/**
 * Sends each file at `paths` to this host's backend for the person, one at
 * a time and in parts, as the agent this process runs as: the ids it keeps
 * them under, for the message to carry. The backend finds the agent as it
 * finds a message's sender, and puts the files in its conversation with
 * the person. Throws an Error with a `code` and nothing shown.
 */
async function uploadForPerson({ backend, requestBackend, sender, paths }) {
  const send = async (body) => (await requestBackend(backend.profile, {
    operation: "team.personal_upload",
    body: { schemaVersion: 1, ...body },
    requiredCapabilities: [TEAM_CAPABILITY],
  }, { ...backend.transportOptions, deadlineMs: BACKEND_DEADLINE_MS })).result;
  const failed = (code, text) => Object.assign(new Error(`${text} Nothing was shown.`), { code });
  const key = `n-${randomBytes(16).toString("hex")}`;
  const attachments = [];
  for (const [number, path] of paths.entries()) {
    const read = readGivenFile(path);
    if (read.problem) throw failed("notify_message_invalid", read.problem);
    const bytes = read.value;
    const name = basename(path);
    let upload;
    try {
      const sha256 = createHash("sha256").update(bytes).digest("hex");
      const begun = await send({
        do: "begin", name, clientId: `${key}-f${number}`, bytes: bytes.length, sha256, agent: sender,
      });
      const refusedAtStart = begun?.refused ?? begun?.refusedAtHome;
      if (refusedAtStart !== undefined || typeof begun?.upload !== "string") {
        throw failed("notify_files_unsent", `Dure refused ${name} (${refusalWords(refusedAtStart)}).`);
      }
      upload = begun.upload;
      for (let offset = 0; offset < bytes.length; offset += UPLOAD_PART_BYTES) {
        const data = bytes.subarray(offset, offset + UPLOAD_PART_BYTES).toString("base64");
        await send({ do: "part", upload, offset, data });
      }
      // Ended, it is the backend's: kept or gone.
      const ending = upload;
      upload = undefined;
      const ended = await send({ do: "end", upload: ending });
      if (ended?.reply?.reply === "uploaded" && typeof ended.reply.attachment === "string") {
        attachments.push(ended.reply.attachment);
        continue;
      }
      throw failed("notify_files_unsent", `Dure refused ${name} (${refusalWords(ended?.refused ?? ended?.refusedAtHome)}).`);
    } catch (error) {
      // One that will not end leaves no room taken.
      if (upload !== undefined) await send({ do: "cancel", upload }).catch(() => undefined);
      if (!(error instanceof BackendTransportError)) throw error;
      const code = backendRefusalCode(error) ?? error.code;
      if (code === "team_upload_rate_limited") {
        throw failed(code, "Rate limited: this agent may send the person nothing more for a while, files included.");
      }
      if (UPLOADS_UNKNOWN.has(code)) {
        throw failed(code, "This host's Dure backend does not take files yet: update Dure on this host.");
      }
      if (code === "team_agent_unknown") {
        throw failed(code, "This host's Dure backend runs no agent here to send files from.");
      }
      throw failed(code, `This host's Dure backend could not take ${name} (${code}).`);
    }
  }
  return attachments;
}

/** Characters nobody sees or that reorder text: the set of
 *  `is_unseen_character` in `crates/dure-hub-protocol/src/notice.rs`. */
const UNSEEN_CHARACTERS = [
  [0x00ad, 0x00ad], [0x034f, 0x034f], [0x061c, 0x061c], [0x115f, 0x1160], [0x17b4, 0x17b5],
  [0x180b, 0x180f], [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f], [0x2800, 0x2800],
  [0x3164, 0x3164], [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfffb], [0x1bca0, 0x1bca3],
  [0x1d173, 0x1d17a], [0xe0000, 0xe00ff], [0xe01f0, 0xe0fff],
];

export function isUnseenCharacter(character) {
  const code = character.codePointAt(0);
  return UNSEEN_CHARACTERS.some(([first, last]) => code >= first && code <= last);
}

/** This pane's Session, which the app resolves to the sending agent. */
function senderSessionId(environment) {
  const sessionId = environment.HMUX_SESSION_ID?.trim();
  return sessionId && sessionId.length <= MAX_SESSION_ID_LENGTH && !/\p{Cc}/u.test(sessionId)
    ? sessionId
    : undefined;
}

/** Whether the Dure app that wrote `descriptor` runs on this host now: an
 *  app leaves its descriptor behind when it quits. One that names no process
 *  counts as running. */
function appRunsHere(descriptor) {
  if (!descriptor) return false;
  const pid = descriptor.processId;
  return !(Number.isSafeInteger(pid) && pid > 0) || processExists(pid);
}

/** Whether the person has the message: kept for them, shown or queued for
 *  a phone. */
function reached(receipt) {
  return receipt.status === "delivered" || receipt.status === "kept";
}

/** The beginning of `text` as the backend's alerts carry it
 *  (`beginning` in crates/dure-app/team/src/conversation.rs): at most
 *  `most` characters, cut at a word in the second half where there is one. */
function beginning(text, most) {
  const characters = [...text];
  if (characters.length <= most) return text;
  const fits = characters.slice(0, Math.max(0, most - 1));
  let end = fits.length;
  // What fits ends where a word does, or is cut at the last space in its
  // second half.
  const atWordEnd = /\p{White_Space}/u.test(characters[fits.length]);
  for (let at = fits.length - 1; !atWordEnd && at >= Math.floor(fits.length / 2); at -= 1) {
    if (/\p{White_Space}/u.test(fits[at])) {
      end = at;
      break;
    }
  }
  return `${fits.slice(0, end).join("").replace(/\p{White_Space}+$/u, "")}…`;
}

/**
 * This host's backend's receipt for `message`, or `{ aside }` when the app's
 * path should reach the person instead, saying why: no backend that takes
 * notices (`none`), one that does not take them now (`unsupported`), one this
 * process cannot reach (`unreachable`), or one that is busy (`busy`). The
 * backend names the sender from the agent this process runs as.
 */
async function noticeFromBackend({ loadBackend, message, attachments, ask, replaces, decisionsRead, progress, environment, requestBackend }) {
  // Reading the recorded profile neither starts nor fails: no backend is null.
  const backend = await loadBackend?.();
  if (!backend?.profile?.expected?.capabilities?.includes(PHONE_HUB_CAPABILITY)) return { aside: { why: "none" } };
  const sender = callerClaim(environment);
  try {
    const response = await requestBackend(backend.profile, {
      operation: "phone_hub.notify",
      body: {
        schemaVersion: 1, text: message, ...(sender ? { sender } : {}),
        ...(attachments.length > 0 ? { attachments } : {}), ...(ask ? { ask } : {}),
        ...(replaces !== undefined ? { replaces } : {}),
        ...(decisionsRead !== undefined ? { decisionsRead } : {}),
        ...(progress ? { progress: true } : {}),
      },
      requiredCapabilities: [PHONE_HUB_CAPABILITY],
    }, { ...backend.transportOptions, deadlineMs: BACKEND_DEADLINE_MS });
    // A receipt reads as the app's does.
    return { ok: true, ...response.result };
  } catch (error) {
    const code = backendRefusalCode(error);
    const failure = code ?? error?.code;
    if (error instanceof BackendTransportError && BACKEND_MAY_HAVE_ACTED.has(failure)) {
      throw Object.assign(new Error(
        "This host's backend did not confirm the outcome. The message may have been kept or shown. It was not sent again."),
      { code: failure });
    }
    if (code === undefined) return { aside: { why: "unreachable", code: failure } };
    if (code === "backend_operation_unsupported") return { aside: { why: "unsupported", code } };
    if (BACKEND_STEPS_ASIDE.has(code)) return { aside: { why: "busy", code } };
    throw Object.assign(new Error(refusedWords({ code, message, attachments, ask, progress })), { code });
  }
}

/**
 * What this host's backend refusing the message means. One from before
 * keeps nothing and takes 280 characters, one from before Dure kept files
 * takes none, and one from before questions refuses a request that asks.
 * A question this backend takes from no agent it runs is refused the same
 * way, and the reason it names does not reach this command.
 */
function refusedWords({ code, message, attachments, ask, progress }) {
  if (code !== "phone_hub_notice_invalid") return `This host's backend could not take the message (${code}). Nothing was shown.`;
  if (progress) {
    return "This host's Dure backend refused the progress update: it requires an agent pane, a non-empty summary, "
      + "and a backend that supports quiet progress. Nothing was shown.";
  }
  if (ask) {
    return "This host's Dure backend refused the question: it takes one only from an agent it runs, "
      + "and one from before Dure took questions takes none. Ask from an agent's pane, update Dure on this host, "
      + "or ask in words, without --option and --field. Nothing was shown.";
  }
  if ([...message].length > MAX_CODE_POINTS) {
    return `This host's backend refused the message: one from before Dure kept messages takes at most ${MAX_CODE_POINTS} characters. Nothing was shown.`;
  }
  if (attachments.length > 0) {
    return "This host's backend refused the message or its files: a backend from before Dure kept files takes none. Nothing was shown.";
  }
  return "This host's backend refused the message. Nothing was shown.";
}

/** Each reason this host's backend did not take the message: what it says,
 * and what to do. One that stayed `busy` takes it once it answers, a long
 * one too, so the same command may be run again. */
const BACKEND_ASIDE = Object.freeze({
  none: { says: () => "this host has no Dure backend that takes messages",
    next: "Update Dure on this host, or start the Dure app." },
  unsupported: { says: () => "this host's Dure backend does not take messages",
    next: "Update Dure on this host, or start the Dure app." },
  unreachable: { says: (code) => `this host's Dure backend did not answer (${code ?? "unreachable"})`,
    next: "Start Dure on this host, or the Dure app." },
  busy: { says: (code) => `this host's Dure backend stayed busy (${code})`,
    next: "Run the same command again shortly.", passes: true },
});

/** Why this host's backend did not take the message. */
function backendAside({ why, code }) {
  return BACKEND_ASIDE[why].says(code);
}

/** Why nothing could show the message: no running app here, and why this
 * host's backend did not take it. */
function noAppMessage(aside) {
  return `No running Dure app was found on this computer, and ${backendAside(aside)}, so nothing was shown. `
    + BACKEND_ASIDE[aside.why].next;
}

/** The app's desktop part beside the backend's phone part, for a backend
 * that told no app: an app from before the notice feed shows it itself.
 * What the backend kept stays kept. */
function withAppDesktop(backend, app) {
  const shown = app.desktop?.status === "shown";
  const queued = backend.phone?.status === "queued";
  const merged = {
    ...app,
    notice: backend.notice ?? app.notice,
    agent: app.agent ?? backend.agent,
    phone: backend.phone,
    status: shown || queued ? "delivered" : backend.kept ? "kept" : app.status,
  };
  for (const field of ["kept", "notKept", "refusal", "summary", "computerLimit"]) {
    if (field in backend) merged[field] = backend[field];
  }
  if ("kept" in backend) merged.alerted = shown || queued;
  if (merged.status === "delivered" || merged.status === "kept") delete merged.retryAfterMs;
  return merged;
}

/**
 * `dure notify --withdraw SEQ`: withdraws the question of message `SEQ`,
 * one this agent asked the person, once it needs no answer any more. Only
 * this host's Dure backend keeps questions.
 */
async function withdraw(values, positionals, { loadBackend, environment, requestBackend, stdout, refuse }) {
  const seq = Number(values.withdraw);
  if (positionals.length > 0 || values.option || values.field || values.many || values.file || values.replaces !== undefined
    || values.permission || values.progress || values["decisions-read"] !== undefined || values.otherwise !== undefined
    || values.by !== undefined || values.in !== undefined) {
    refuse("notify_usage", "--withdraw SEQ takes nothing else: it sends no message.");
    return 2;
  }
  if (!/^[1-9][0-9]*$/u.test(values.withdraw) || !Number.isSafeInteger(seq)) {
    refuse("notify_usage", "--withdraw takes the number of the question's message, as its receipt gave it.");
    return 2;
  }
  const sender = callerClaim(environment);
  if (!sender) {
    refuse("notify_usage", "Only an agent withdraws a question it asked: run dure notify --withdraw in its pane.");
    return 2;
  }
  const backend = await loadBackend?.();
  if (!backend?.profile?.expected?.capabilities?.includes(TEAM_CAPABILITY)) {
    refuse("notify_question_unsent", "Questions are kept only by this host's Dure backend, and it does not keep them here: "
      + "update Dure on this host, or start the Dure app.");
    return 1;
  }
  let withdrawn;
  try {
    withdrawn = await withdrawQuestion({ backend, requestBackend, sender, seq });
  } catch (error) {
    const code = backendRefusalCode(error) ?? error?.code ?? "backend_transport_failed";
    refuse(code, `This host's Dure backend could not withdraw the question (${code}).`);
    return 1;
  }
  if (!withdrawn.ok) {
    refuse(withdrawn.code, withdrawn.message);
    return 1;
  }
  stdout(values.json
    ? `${JSON.stringify({ ok: true, withdrawn: seq })}\n`
    : `Withdrew the question of message ${seq}: the person no longer sees it waiting.\n`);
  return 0;
}

/**
 * Runs `dure notify` and returns its exit code. This host's backend owns the
 * text rules, the budgets and the receipt when it takes notices; otherwise
 * the app does. This checks the rules early and prints.
 */
export async function runNotifyCommand(args, {
  loadDescriptor,
  loadBackend = recordedLocalBackend,
  environment = process.env,
  stdout = (text) => process.stdout.write(text),
  stderr = (text) => process.stderr.write(text),
  request = requestAppControl,
  requestBackend: requestOnce = performBackendProfileRequest,
  pause,
}) {
  const options = Object.fromEntries(Object.entries(NOTIFY_OPTIONS).flatMap(([name, option]) =>
    [[`--${name}`, option.type === "string" ? 1 : 0], ...(option.short ? [[`-${option.short}`, 0]] : [])]));
  const classified = classifyMessageArgs(args, { options, inlineValues: true });
  if (classified.outcome === "error") {
    stderr(`${misplacedMessageOption(classified.token)}\n`);
    return 2;
  }
  let values;
  let positionals;
  try {
    ({ values, positionals } = parseArgs({ args, allowPositionals: true, options: NOTIFY_OPTIONS }));
  } catch (error) {
    const last = args.at(-1);
    if (error.code === "ERR_PARSE_ARGS_INVALID_OPTION_VALUE" && options[last] === 1) {
      stderr(missingOptionValue(last) + "\n");
      return 2;
    }
    const to = error.code === "ERR_PARSE_ARGS_UNKNOWN_OPTION" && error.message.startsWith("Unknown option '--to'");
    stderr(to ? `${NO_TO}\n` : `${error.message}\n\n${NOTIFY_FORMS}\n`);
    return 2;
  }
  if (values.help) {
    stdout(`${NOTIFY_HELP}\n`);
    return 0;
  }
  const refuse = (code, message, extra = {}) => {
    stderr(values.json
      ? `${JSON.stringify({ ok: false, error: { code, message, ...extra } })}\n`
      : `${message}\n`);
  };
  // A request the backend refused at admission ran nothing: it is sent
  // again for a few seconds, so a busy backend still keeps the message.
  const requestBackend = (profile, asked, options) =>
    requestPastAdmission(() => requestOnce(profile, asked, options), { pause });
  if (values.withdraw !== undefined) {
    return withdraw(values, positionals, { loadBackend, environment, requestBackend, stdout, refuse });
  }
  if (positionals.length === 0) {
    refuse("notify_usage", `A message is required.\n\n${NOTIFY_FORMS}`);
    return 2;
  }
  const asked = askFromValues(values);
  if (asked.usage) {
    refuse("notify_usage", asked.usage);
    return 2;
  }
  const { ask } = asked;
  const decisions = decisionsReadFrom(values, ask);
  if (decisions.usage) {
    refuse("notify_usage", decisions.usage);
    return 2;
  }
  const { replaces, usage: replacesUsage } = replacesFrom(values);
  if (replacesUsage) {
    refuse("notify_usage", replacesUsage);
    return 2;
  }
  const message = trimWhiteSpace(positionals.join(" "));
  const agent = Boolean(callerClaim(environment));
  const problem = noticeTextProblem(message, { kept: agent });
  if (problem) {
    refuse("notify_message_invalid", problem.message, { reason: problem.reason });
    return 2;
  }
  const paths = (values.file ?? []).map((file) => resolve(file));
  const progress = Boolean(values.progress);
  if (progress && !agent) {
    refuse("notify_usage", "Only an agent sends quiet progress: run dure notify --progress in an agent's pane.");
    return 2;
  }
  if (progress && (ask || values.permission || paths.length > 0 || values["decisions-read"] !== undefined
    || values.otherwise !== undefined || values.by !== undefined || values.in !== undefined)) {
    refuse("notify_usage", "--progress cannot be combined with --option, --field, --permission, --file or --otherwise: decisions and blockers surface via plain dure notify.");
    return 2;
  }
  if (paths.length > 0 && !agent) {
    refuse("notify_usage", "Only an agent's message carries files: run dure notify --file in an agent's pane.");
    return 2;
  }
  if (ask && !agent) {
    refuse("notify_usage", "Only an agent asks the person: run dure notify --option or --field in an agent's pane.");
    return 2;
  }
  const fileProblem = filesProblem(paths);
  if (fileProblem) {
    refuse("notify_message_invalid", fileProblem);
    return 2;
  }
  // Only this host's backend keeps files: they go to it first, and the
  // message names them.
  let attachments = [];
  let loadNoticeBackend = loadBackend;
  if (paths.length > 0) {
    const backend = await loadBackend?.();
    const capabilities = backend?.profile?.expected?.capabilities ?? [];
    if (!capabilities.includes(PHONE_HUB_CAPABILITY)) {
      refuse("notify_files_unsent", `Files go only through this host's Dure backend, and ${backendAside({ why: "none" })}. `
        + "Nothing was shown.");
      return 1;
    }
    if (!capabilities.includes(TEAM_CAPABILITY)) {
      refuse("notify_files_unsent", "This host's Dure backend does not take files yet: update Dure on this host. "
        + "Nothing was shown.");
      return 1;
    }
    loadNoticeBackend = async () => backend;
    const unreplaced = replaces === undefined ? null : await replacingProblem({ backend, requestBackend });
    if (unreplaced) {
      refuse(unreplaced.code, unreplaced.message);
      return 1;
    }
    try {
      attachments = await uploadForPerson({ backend, requestBackend, sender: callerClaim(environment), paths });
    } catch (error) {
      refuse(error.code, error.message);
      return error.code === "notify_message_invalid" ? 2 : 1;
    }
  }
  // A backend that keeps what the person decided holds a question until
  // the agent read it; a permission is never held (#2846). Nor is one with
  // files: they reached the backend first, and a held question would leave
  // them there until the daily sweep, to be sent once more.
  let decisionsRead;
  if (ask && !ask.permission && attachments.length === 0) {
    const backend = await loadNoticeBackend?.();
    loadNoticeBackend = async () => backend;
    if (await decisionsOffered({ backend, requestBackend })) decisionsRead = decisions.read ?? 0;
  }
  let fromBackend;
  let aside = { why: "none" };
  try {
    const answer = await noticeFromBackend({
      loadBackend: loadNoticeBackend, message, attachments, ask, replaces, decisionsRead, progress, environment, requestBackend,
    });
    if (answer?.aside) aside = answer.aside;
    else fromBackend = answer;
  } catch (error) {
    refuse(error.code, error.message);
    return error.code === "phone_hub_notice_invalid" ? 2 : 1;
  }
  if (fromBackend?.status === "held") {
    const command = sendAnywayCommand(args, fromBackend.held.newest);
    stdout(values.json
      ? `${JSON.stringify({ ...fromBackend, ok: false, command })}\n`
      : `${heldWords(fromBackend, command)}\n`);
    return 3;
  }
  // Only this host's backend keeps files, questions and quiet progress; the app shows words.
  if (!fromBackend && progress) {
    refuse("notify_progress_unsent", `Quiet progress goes only through this host's Dure backend, and ${backendAside(aside)}. `
      + "Nothing was shown.");
    return 1;
  }
  if (!fromBackend && attachments.length > 0) {
    refuse("notify_files_unsent", `Files go only through this host's Dure backend, and ${backendAside(aside)}. `
      + "Nothing was shown.");
    return 1;
  }
  if (!fromBackend && ask) {
    refuse("notify_question_unsent", `A question goes only through this host's Dure backend, and ${backendAside(aside)}. `
      + "Nothing was shown.");
    return 1;
  }
  // With no app running on this host, an app that took the message runs
  // on another computer, and the receipt says so.
  const descriptor = loadDescriptor();
  const print = (receipt) => {
    const said = values.json ? JSON.stringify(receipt) : describeNotifyReceipt(receipt, { ask, files: values.file, replaces, appHere: appRunsHere(descriptor) });
    stdout(`${said}\n`);
    return reached(receipt) ? 0 : 1;
  };
  // Shown, queued for a phone, rate limited, quiet progress, or told to an app that did not
  // answer in time: the backend's receipt is the answer.
  if (fromBackend && (progress || fromBackend.desktop?.reason !== "no_app")) return print(fromBackend);
  const appTakesNotices = Array.isArray(descriptor?.capabilities) && descriptor.capabilities.includes(NOTIFY_CAPABILITY);
  // The backend told no app. What it kept, or a phone it queued the message
  // for, is the answer when no app can show it; the receipt goes with any
  // refusal.
  if (fromBackend && !appTakesNotices) {
    if (reached(fromBackend)) return print(fromBackend);
    if (descriptor) {
      refuse("client_outdated",
        "Please update the running Dure app: it does not support dure notify yet. Nothing was shown.",
        { receipt: fromBackend });
    } else {
      refuse("client_unavailable",
        "No running Dure app could show the message, and no phone could be sent it.", { receipt: fromBackend });
    }
    return 1;
  }
  if (!descriptor) {
    refuse("client_unavailable", noAppMessage(aside));
    return 1;
  }
  // Only this host's backend keeps a long message; the app shows 280
  // characters. One that stayed busy keeps it when it is sent again.
  if (!fromBackend && [...message].length > MAX_CODE_POINTS) {
    const refused = `The message is longer than ${MAX_CODE_POINTS} characters. Only this `
      + `host's Dure backend keeps a longer one, and ${backendAside(aside)}. Nothing was shown.`;
    const { passes, next } = BACKEND_ASIDE[aside.why];
    if (passes) {
      refuse(aside.code, `${refused} ${next}`);
      return 1;
    }
    refuse("notify_message_invalid", refused, { reason: "too_long" });
    return 2;
  }
  if (!Array.isArray(descriptor.capabilities) || !descriptor.capabilities.includes(NOTIFY_CAPABILITY)) {
    refuse("client_outdated", "Please update the running Dure app: it does not support dure notify yet. Nothing was shown.");
    return 1;
  }
  const sessionId = senderSessionId(environment);
  let receipt;
  try {
    // What the backend's alerts show, without what looks like a secret;
    // a backend from before says nothing of it.
    const shown = typeof fromBackend?.shown === "string" ? fromBackend.shown : beginning(message, MAX_CODE_POINTS);
    receipt = await request({ descriptor, path: "/agent/notify", body: { message: shown, ...(sessionId ? { sessionId } : {}) } });
  } catch (error) {
    if (fromBackend && reached(fromBackend)) return print(fromBackend);
    const code = typeof error?.code === "string" ? error.code : "client_request_failed";
    refuse(code, error instanceof Error ? error.message : String(error), fromBackend ? { receipt: fromBackend } : {});
    return code === "notify_message_invalid" ? 2 : 1;
  }
  return print(fromBackend ? withAppDesktop(fromBackend, receipt) : receipt);
}
