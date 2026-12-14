import { parseArgs } from "node:util";
import { requestAppControl } from "./app-control-client.mjs";
import { BackendTransportError, backendTransportErrorReport, performBackendProfileRequest } from "./backend-transport.mjs";
import { callerClaim } from "./contracts/caller-agent-environment.mjs";

const NOTIFY_CAPABILITY = "agent.notify_v1";
/** The backend's phone hub, which takes notices once it lists `notices.v1`
 * (crates/dure-app/control-plane/src/phone_hub/notices.rs). */
const PHONE_HUB_CAPABILITY = "phone_hub.v1";
/** What a backend answers while it does not take notices, or is busy: the
 * app's path is then the one that reaches the person. */
const BACKEND_STEPS_ASIDE = new Set(["backend_operation_unsupported", "recovering", "backend_busy"]);
/** How long this host's backend may take: it waits up to 3 s for the apps it
 * told, and a backend that does not answer by then is not waited for. */
const BACKEND_DEADLINE_MS = 6_000;
/** Transport failures after the request reached the backend: it may have
 * shown the message through an app's notice feed already, so the app is not
 * asked again. */
const BACKEND_MAY_HAVE_ACTED = new Set([
  "backend_transport_timeout",
  "backend_transport_aborted",
  "backend_transport_output_limit",
  "backend_transport_malformed_response",
]);
const MAX_CODE_POINTS = 280;
const MAX_SESSION_ID_LENGTH = 512;
/** Where reaching the person from a host without the app is tracked. */
const BACKEND_HOST_ISSUE = "https://github.com/hebbianai/dure/issues/1297";

const NOTIFY_HELP = `dure notify <message...> [--json]

Show the person one short message as a desktop notification from the running
Dure app on this computer. Inside an agent's pane it is titled with that agent
and project, and clicking it opens the agent; anywhere else it is titled
"Message from a command". The phone does not receive these messages yet, and
from a host that runs only the Dure backend, such as a server or an SSH host,
nothing reaches the person yet: ${BACKEND_HOST_ISSUE}

Words are joined with spaces. The message is 1 to 280 characters; line breaks
are kept, and other control characters, invisible characters and characters that
reorder text are refused. Each sender may send 3 at once, then 1 every 20 seconds,
and at most 30 an hour. While 256 senders have each sent within the hour, a new
sender waits. Settings > Notifications > Messages from agents turns them off.

Exit 0 when the message was shown, 1 when nothing was shown (notifications
off, rate limited, failed, or no running app), 2 for a usage error.
--json prints the receipt; put -- before a message that starts with -.`;

/** The app's admission rules, checked first so a mistake is reported at
 *  once. The app applies them again and its answer is the one that counts. */
function noticeTextProblem(text) {
  const characters = [...text];
  if (trimWhiteSpace(text) === "") return { reason: "empty", message: "The message is empty." };
  if (characters.length > MAX_CODE_POINTS) {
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

function surface({ status, reason }) {
  const label = status.replaceAll("_", " ");
  return reason ? `${label} (${reason})` : label;
}

/** One line for a person reading the terminal. */
function describeNotifyReceipt(receipt) {
  if (receipt.status === "rate_limited") {
    const seconds = Math.max(1, Math.ceil((receipt.retryAfterMs ?? 0) / 1000));
    return `Rate limited; nothing was shown. Try again in ${seconds} s.`;
  }
  const sender = receipt.agent
    ? [receipt.agent.name, receipt.agent.project].filter(Boolean).join(" · ")
    : "a command";
  const outcome = receipt.status === "delivered" ? "Delivered" : "Not delivered";
  return `${outcome} from ${sender}: desktop ${surface(receipt.desktop)}, phone ${surface(receipt.phone)}.`;
}

/** This host's own backend as its catalog records it, or null. Reading it
 * never starts the service. */
async function recordedBackend() {
  const { recordedLocalBackend } = await import("./session-query-collector.mjs");
  return recordedLocalBackend();
}

/** The remote code of a backend's refusal, if the backend answered at all. */
function backendRefusal(error) {
  if (!(error instanceof BackendTransportError)) return undefined;
  return backendTransportErrorReport(error).error.remoteCode;
}

/**
 * This host's backend's receipt for `message`, or undefined when the app's
 * path should reach the person instead: no backend, one that does not take
 * notices, one this process cannot reach, or one that is busy. The backend
 * names the sender from the agent this process runs as.
 */
async function noticeFromBackend({ loadBackend, message, environment, requestBackend }) {
  // Reading the recorded profile neither starts nor fails: no backend is null.
  const backend = await loadBackend?.();
  if (!backend?.profile?.expected?.capabilities?.includes(PHONE_HUB_CAPABILITY)) return undefined;
  const sender = callerClaim(environment);
  try {
    const response = await requestBackend(backend.profile, {
      operation: "phone_hub.notify",
      body: { schemaVersion: 1, text: message, ...(sender ? { sender } : {}) },
      requiredCapabilities: [PHONE_HUB_CAPABILITY],
    }, { ...backend.transportOptions, deadlineMs: BACKEND_DEADLINE_MS });
    // A receipt reads as the app's does.
    return { ok: true, ...response.result };
  } catch (error) {
    const code = backendRefusal(error);
    if (code === undefined && error instanceof BackendTransportError && BACKEND_MAY_HAVE_ACTED.has(error.code)) {
      throw Object.assign(new Error(
        "This host's backend took the message but did not say what became of it; it may have been shown. It was not sent again."),
      { code: error.code });
    }
    if (code === undefined || BACKEND_STEPS_ASIDE.has(code)) return undefined;
    throw Object.assign(new Error(code === "phone_hub_notice_invalid"
      ? "This host's backend refused the message. Nothing was shown."
      : `This host's backend could not take the message (${code}). Nothing was shown.`), { code });
  }
}

/** The app's desktop part beside the backend's phone part, for a backend
 * that told no app: an app from before the notice feed shows it itself. */
function withAppDesktop(backend, app) {
  const shown = app.desktop?.status === "shown";
  const queued = backend.phone?.status === "queued";
  const merged = {
    ...app,
    notice: backend.notice ?? app.notice,
    agent: app.agent ?? backend.agent,
    phone: backend.phone,
    status: shown || queued ? "delivered" : app.status,
  };
  if (merged.status === "delivered") delete merged.retryAfterMs;
  return merged;
}

/**
 * Runs `dure notify` and returns its exit code. This host's backend owns the
 * text rules, the budgets and the receipt when it takes notices; otherwise
 * the app does. This checks the rules early and prints.
 */
export async function runNotifyCommand(args, {
  loadDescriptor,
  loadBackend = recordedBackend,
  environment = process.env,
  stdout = (text) => process.stdout.write(text),
  stderr = (text) => process.stderr.write(text),
  request = requestAppControl,
  requestBackend = performBackendProfileRequest,
}) {
  let values;
  let positionals;
  try {
    ({ values, positionals } = parseArgs({ args, allowPositionals: true, options: {
      json: { type: "boolean" }, help: { type: "boolean", short: "h" },
    } }));
  } catch (error) {
    stderr(`${error.message}\n\n${NOTIFY_HELP}\n`);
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
  if (positionals.length === 0) {
    refuse("notify_usage", `A message is required.\n\n${NOTIFY_HELP}`);
    return 2;
  }
  const message = trimWhiteSpace(positionals.join(" "));
  const problem = noticeTextProblem(message);
  if (problem) {
    refuse("notify_message_invalid", problem.message, { reason: problem.reason });
    return 2;
  }
  let fromBackend;
  try {
    fromBackend = await noticeFromBackend({ loadBackend, message, environment, requestBackend });
  } catch (error) {
    refuse(error.code, error.message);
    return error.code === "phone_hub_notice_invalid" ? 2 : 1;
  }
  const print = (receipt) => {
    stdout(`${values.json ? JSON.stringify(receipt) : describeNotifyReceipt(receipt)}\n`);
    return receipt.status === "delivered" ? 0 : 1;
  };
  // Shown, queued for a phone, rate limited, or told to an app that did not
  // answer in time: the backend's receipt is the answer.
  if (fromBackend && fromBackend.desktop?.reason !== "no_app") return print(fromBackend);
  const descriptor = loadDescriptor();
  const appTakesNotices = Array.isArray(descriptor?.capabilities) && descriptor.capabilities.includes(NOTIFY_CAPABILITY);
  // The backend told no app. A phone it queued the message for is the answer
  // when no app can show it; the receipt goes with any refusal.
  if (fromBackend && !appTakesNotices) {
    if (fromBackend.phone?.status === "queued") return print(fromBackend);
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
    refuse("client_unavailable",
      "No running Dure app was found on this computer, so nothing was shown. dure notify shows " +
      "messages through the Dure app on the same computer; from a host that runs only the Dure " +
      "backend, such as a server or an SSH host, it cannot reach your other computers or your " +
      `phone yet: ${BACKEND_HOST_ISSUE}`);
    return 1;
  }
  if (!Array.isArray(descriptor.capabilities) || !descriptor.capabilities.includes(NOTIFY_CAPABILITY)) {
    refuse("client_outdated", "Please update the running Dure app: it does not support dure notify yet. Nothing was shown.");
    return 1;
  }
  const sessionId = senderSessionId(environment);
  let receipt;
  try {
    receipt = await request({ descriptor, path: "/agent/notify", body: { message, ...(sessionId ? { sessionId } : {}) } });
  } catch (error) {
    if (fromBackend?.phone?.status === "queued") return print(fromBackend);
    const code = typeof error?.code === "string" ? error.code : "client_request_failed";
    refuse(code, error instanceof Error ? error.message : String(error), fromBackend ? { receipt: fromBackend } : {});
    return code === "notify_message_invalid" ? 2 : 1;
  }
  return print(fromBackend ? withAppDesktop(fromBackend, receipt) : receipt);
}
