/**
 * A `dure notify` receipt in words, for whoever reads the terminal: where the
 * message went, and why a part of it did not alert. `--json` keeps the codes,
 * and a status or reason this build has no words for reads as its code.
 */
import { formatDuration } from "./hub-run-records.mjs";
import { notAskedWords } from "./notify-ask.mjs";
import { notReplacedWords, messageNumberLines } from "./notify-replaces.mjs";

/** Why an agent's message was not kept, as `notKept` says it. */
const NOT_KEPT = {
  store_unavailable: "Dure could not keep it just now",
  refused: "Dure refused to keep it",
  no_pending_request: "no message from the person is awaiting an answer",
};

/** This computer's limits, which all its senders share, by the name the
 *  backend gives the one that held back an agent's message's notification
 *  (`computerLimit`). */
const COMPUTER_LIMITS = {
  pace: (most) => `this computer's ${most} notifications at once, shared by every agent on it, are spent`,
  day: (most) => `this computer's ${most} notifications for today (UTC), shared by every agent on it, are spent`,
};

/** Why an app that was told did not show the message, by the reason it
 *  answers with (`DESKTOP_REASONS` in
 *  crates/dure-app/control-plane/src/phone_hub/notices.rs). */
const APP_SAYS = {
  muted: "the person muted this agent",
  rate_limited: "rate limited",
  visible: "the person already has it in view",
  throttled: "another notification was shown just before",
  no_agent: "the app does not know this agent",
};

/** Why this host's backend told no app. */
const HOST_SAYS = {
  no_app: "no Dure app is connected to this host",
  computer_limit: "this computer's notification limits held it back",
  not_kept: "a notification would show only part of it",
  replaces: "it replaces a message the person has not written after",
};

/** Why neither part alerts while the person has these notifications off in
 *  Settings > Notifications: all of them, or Messages from agents. */
const TURNED_OFF = "these notifications are off in Settings";

/** What each part of a receipt came to, by its `status`: the words for it
 *  (`says`) and why, by its `reason` (`whys`) or whatever the reason
 *  (`why`). */
const DESKTOP = {
  shown: { says: "shown" },
  disabled: { says: "not shown", why: TURNED_OFF },
  permission_denied: { says: "not shown", why: "the system does not let Dure show notifications" },
  failed: { says: "not shown", why: "the app could not show it" },
  unconfirmed: { says: "unconfirmed", why: "the app was told and has not said whether it showed it" },
  not_sent: { says: "not shown", whys: { ...APP_SAYS, ...HOST_SAYS } },
};
const PHONE = {
  queued: { says: "queued" },
  not_sent: {
    says: "not alerted",
    whys: {
      muted: APP_SAYS.muted,
      rate_limited: APP_SAYS.rate_limited,
      computer_limit: HOST_SAYS.computer_limit,
      not_kept: HOST_SAYS.not_kept,
      replaces: HOST_SAYS.replaces,
      off: TURNED_OFF,
      no_phone: "no phone paired with this host gets messages",
      no_push_service: "this host has no push service it can use",
      not_registered: "no paired phone is registered with the push service yet",
      no_agent: "the sender is not an agent a phone can list",
      // The app's own answer, where no backend took the message.
      unsupported: "only this host's Dure backend alerts phones, and it did not take the message",
    },
  },
};

/** Said of a kept message that notified nobody yet, and of one that only an
 *  app took and has not confirmed: both read like a failure to an agent that
 *  would send again. */
const KEPT_ONCE = " The person reads it in your conversation: don't send it again.";
const MAY_HAVE_SHOWN = " It may have been shown: don't send it again.";

/** On a host with no Dure app of its own, the app that took a message, an
 *  agent's or a command's, runs on the person's computer, which hands it to
 *  the phones paired with it by its own settings (`relayToPhones` in
 *  src/lib/agents/agentNoticeFeed.ts). This host's phone part says nothing
 *  of those. */
const OTHER_PHONES = "Whether a phone paired with the person's computer alerts is decided on that computer, not on this host.";

/** What a message that asks nothing left of that limit for questions
 *  (`forQuestions`, #3229); nothing for a question, which may spend it. */
function keptForQuestions(count) {
  if (!Number.isSafeInteger(count) || count < 1) return "";
  return `, and ${count} more ${count === 1 ? "is" : "are"} kept for questions (--option or --field)`;
}

/** Which of this computer's limits held a kept message's notification back
 *  and when notifications go again; none for a backend that does not say. */
function heldByComputer(limit) {
  const spent = COMPUTER_LIMITS[limit?.limit];
  if (!spent) return undefined;
  const again = `notifications go again in ${formatDuration(Math.max(1_000, limit.againInMs))}`;
  return `${spent(limit.most)}${keptForQuestions(limit.forQuestions)}; ${again}`;
}

/** One part of a receipt in words: what it came to, and why. */
function partWords(table, { status, reason }) {
  const known = Object.hasOwn(table, status) ? table[status] : { says: status.replaceAll("_", " ") };
  const why = known.whys && Object.hasOwn(known.whys, reason) ? known.whys[reason] : known.why ?? reason;
  return { says: known.says, why };
}

/** Both parts as one sentence. A reason they share is said once. */
function partsWords({ desktop, phone }) {
  const [onDesktop, onPhone] = [partWords(DESKTOP, desktop), partWords(PHONE, phone)];
  if (onDesktop.why && onDesktop.why === onPhone.why) {
    return `desktop ${onDesktop.says} and phone ${onPhone.says} (${onDesktop.why}).`;
  }
  const said = (name, { says, why }) => (why ? `${name} ${says} (${why})` : `${name} ${says}`);
  return `${said("desktop", onDesktop)}, ${said("phone", onPhone)}.`;
}

/** Whether an app took the message: it answered, or was told and has not
 *  yet. Only this host's backend says `not_sent` for a reason of its own. */
function anAppTookIt({ status, reason }) {
  return status !== "not_sent" || Object.hasOwn(APP_SAYS, reason);
}

/** Whether `OTHER_PHONES` is to be said: of a message that an app on another
 *  computer took, and that this host alerted no phone of. */
function otherPhonesMayAlert(receipt, appHere) {
  return !appHere && receipt.phone.status !== "queued" && anAppTookIt(receipt.desktop);
}

/** One line for whoever reads the terminal. `appHere`: whether a Dure app
 *  runs on this host. `files`: the paths the message carries, as given, and
 *  `replaces` the message it was to replace. */
export function describeNotifyReceipt(receipt, { ask, files = [], replaces, appHere } = {}) {
  const notAsked = receipt.notKept === "refused" ? notAskedWords(receipt.refusal) : undefined;
  if (notAsked) return `Not asked: ${notAsked} Nothing was shown.`;
  const notReplaced = receipt.notKept === "refused" ? notReplacedWords(receipt.refusal, replaces) : undefined;
  if (notReplaced) return `Not sent: ${notReplaced} Nothing was shown.`;
  const said = describeKeptReceipt(receipt, appHere);
  const seq = receipt.kept?.seq;
  return ask && Number.isSafeInteger(seq)
    ? `${said}\nThe question is message ${seq}; dure notify --withdraw ${seq} withdraws it.`
    : [said, ...messageNumberLines(receipt.kept, files)].join("\n");
}

function describeKeptReceipt(receipt, appHere) {
  const notKept = NOT_KEPT[receipt.notKept];
  if (receipt.status === "rate_limited") {
    const seconds = Math.max(1, Math.ceil((receipt.retryAfterMs ?? 0) / 1000));
    const what = receipt.notKept === "rate_limited" ? "nothing was kept or shown" : "nothing was shown";
    return `Rate limited; ${what}. Try again in ${seconds} s.`;
  }
  const sender = receipt.agent
    ? [receipt.agent.name, receipt.agent.project].filter(Boolean).join(" · ")
    : "a command";
  if (receipt.progress) {
    if (receipt.kept) {
      return `Kept quiet progress for the person from ${sender} (no desktop or phone alert). It is not your answer: the person still waits for that.`;
    }
    return notKept
      ? `Progress not kept from ${sender}: ${notKept}.`
      : `Progress not kept from ${sender}.`;
  }
  const parts = `${partsWords(receipt)}${otherPhonesMayAlert(receipt, appHere) ? ` ${OTHER_PHONES}` : ""}`;
  // An app was told and has not said what it did: it may still show it.
  const unconfirmed = receipt.desktop.status === "unconfirmed";
  if (receipt.kept) {
    if (receipt.summary) {
      const { atMs, pending } = receipt.summary;
      const time = new Date(atMs).toISOString().slice(11, 19);
      const kept = `Kept for the person from ${sender}. Alert bundled in the Work summary`;
      if (pending) return `${kept} scheduled for ${time} UTC.${KEPT_ONCE}`;
      return `${kept} at ${time} UTC. ${parts[0].toUpperCase()}${parts.slice(1)}`;
    }
    if (receipt.status === "delivered") return `Kept for the person and delivered from ${sender}: ${parts}`;
    const held = heldByComputer(receipt.computerLimit);
    if (held) return `Kept for the person from ${sender}, with no notification: ${held}.${KEPT_ONCE}`;
    return `Kept for the person from ${sender}${unconfirmed ? "" : ", with no notification"}: ${parts}${KEPT_ONCE}`;
  }
  const outcome = receipt.status === "delivered" ? "Delivered" : unconfirmed ? "Sent" : "Not delivered";
  // One Dure should have kept and didn't is the agent's to send again.
  const line = `${outcome} from ${sender}: ${parts}${outcome === "Sent" && !notKept ? MAY_HAVE_SHOWN : ""}`;
  return notKept ? `Not kept: ${notKept}. ${line}` : line;
}
