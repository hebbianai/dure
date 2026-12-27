/** The Host draft guard's command-line options, shared by every command
 * that writes automated input to a terminal (`dure send`, `dure enter`,
 * `dure send-keys`), so each waits and opts out the same way. */

const DEFAULT_DRAFT_WAIT_SECONDS = 30;
const MAX_DRAFT_WAIT_SECONDS = 60;

/** Draft-guard options precede `--` like the other send flags. The guard is
 * on by default. --ignore-draft writes over the user's unsubmitted draft
 * (`overDraft`), still waiting up to --draft-wait for an open question,
 * approval prompt or dialog, what the user's Enter may have opened, or a
 * brief on its way, to clear. */
export function extractDraftGuard(args) {
  const remaining = [];
  let waitSeconds;
  let ignore = false;
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (argument === "--ignore-draft") {
      ignore = true;
      continue;
    }
    if (argument === "--draft-wait") {
      const value = args[++index];
      if (value === undefined || !/^(0|[1-9][0-9]*)$/.test(value) || Number(value) > MAX_DRAFT_WAIT_SECONDS) {
        throw new Error(`--draft-wait requires whole seconds from 0 to ${MAX_DRAFT_WAIT_SECONDS}`);
      }
      waitSeconds = Number(value);
      continue;
    }
    remaining.push(argument);
  }
  return {
    remaining,
    flags: [...(ignore ? ["--ignore-draft"] : []), ...(waitSeconds !== undefined ? ["--draft-wait"] : [])],
    draftGuard: { waitMs: (waitSeconds ?? DEFAULT_DRAFT_WAIT_SECONDS) * 1000, ...(ignore ? { overDraft: true } : {}) },
  };
}

/** `dure send-keys` options. --ignore-draft writes every key as typed there,
 * so an Enter answers whatever is open: it is the explicit tool for a dialog
 * the user asked you to answer, and takes no wait. */
export function extractKeysDraftGuard(args) {
  const guard = extractDraftGuard(args);
  if (!guard.draftGuard.overDraft) return guard;
  if (guard.flags.length > 1) throw new Error("Choose either --draft-wait or --ignore-draft");
  return { ...guard, draftGuard: null };
}

/** Says on stderr that guarded input reached `name` as ordinary input, and
 * what enables the guard; the delivery receipt stays as it was. Input over
 * the draft (`overDraft`) did not wait for an open prompt or dialog. */
export function warnUnguardedDelivery(command, name, cause, overDraft = false) {
  process.stderr.write(overDraft
    ? `${command}: warning: ${name} was sent as ordinary input, which an open question, approval ` +
      `prompt or dialog there would take as its answer: ${cause}.\n`
    : `${command}: warning: ${name} was sent without waiting for an unsubmitted user draft; ` +
      `${cause} to enable the guard.\n`,
  );
}

/** What holds the keys after the user's Enter: no program says that a list or
 * panel it opened is on screen, so the Host waits for what shows it is not. */
const ENTER_OPENED = "they pressed Enter, and what that opened (such as a /model list) may still be on screen";
const ENTER_SETTLES = "what their Enter opened clears once the agent starts new work or Dure sees its prompt again";

/** Actionable guidance for the two stable draft-guard refusal codes. Only
 * input that carries text has a durable message to queue instead; a bare
 * Enter (`dure enter`) is retried or forced, and forcing is also how the
 * caller submits its own `--no-enter` text, which no wait clears. A write
 * over the draft (`--ignore-draft`) is refused only for what holds the keys. */
export function draftGuardGuidance(code, draftGuard, text) {
  if (code === "hmux_input_draft_pending") {
    const waited = draftGuard ? ` after waiting ${draftGuard.waitMs / 1000}s` : "";
    const retry = ` Retry later (raise --draft-wait to wait longer)${text ? " or use --track to queue a durable message" : ""}.`;
    if (draftGuard?.overDraft) {
      return ` The target terminal is still held for its user${waited}, so nothing was sent:` +
        " the agent there shows a question or approval prompt, a first-run question (such as Claude's" +
        " Code Mode question), or another dialog, that only they should answer, or it isn't reading yet" +
        " because it has not got past its start (such as an account that is not signed in), or it has not taken" +
        ` the brief it was started with yet, or ${ENTER_OPENED}.` +
        " --ignore-draft writes over text they typed, but never into" +
        " those; the guard clears when the user answers the first-run question or signs in, and when the agent" +
        ` moves past its prompt or dialog or takes its brief; ${ENTER_SETTLES}.${retry}` +
        " To answer a dialog for the user, when they asked you to, use dure send-keys --ignore-draft," +
        " but never at a question whether to trust a folder.";
    }
    return ` The target terminal is still reserved for its user${waited}, so nothing was sent:` +
      ` either they typed text they have not submitted, or ${ENTER_OPENED},` +
      " or the agent there shows a question or approval" +
      " prompt, a first-run question (such as Claude's Code Mode question), or another dialog, that only" +
      " they should answer, or it isn't reading yet because it has not got past its start (such as an account" +
      " that is not signed in), or it has not taken the brief it was started with, or the message sent before" +
      " yours, yet. The guard clears when" +
      " the user submits (presses Enter) or erases every typed character with Backspace, when the user" +
      " answers the first-run question or signs in, and when the agent moves past its prompt or dialog or takes its" +
      ` brief or that message; ${ENTER_SETTLES}; input Dure cannot count stays a draft until Enter.${retry}` +
      " --ignore-draft writes over the user's draft; a current local session still holds it for a prompt," +
      " a dialog or what their Enter opened, but through the Dure app (SSH agents, --idempotency-key, --window-label) or to a" +
      " session started before guarded writes over a draft it goes as typed and answers what is open;" +
      (text
        ? " use it only when the user asks for that."
        : " use it only when the user asks for that, or to submit text you sent with" +
          " dure send --no-enter. That text stays a draft until Enter, so no wait clears it;" +
          " check with dure read that only your text stands at the prompt first.");
  }
  if (code === "hmux_input_draft_guard_unavailable") {
    return " The target's Hmux runtime predates draft-guarded input, so Dure cannot rule out" +
      " unsubmitted user input there and nothing was sent. Restart or rehost the target session" +
      " to update its runtime, or resend with --ignore-draft to accept that the text may merge" +
      " with what the user is typing, and answer an open prompt or dialog.";
  }
  return "";
}
