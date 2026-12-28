import { backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { validTransportToken } from "./backend-transport-error.mjs";
import { CommandExit } from "./process-exit.mjs";
import { unknownMessageFlag } from "./message-arguments.mjs";

// How a `dure send` that failed says so: its sentence on stderr and, with
// --json, one dure.send/v1 report on stdout, beside the receipt a send that
// succeeds prints there. Every send path states its failures as a
// SendFailure, so a caller can tell from the report alone whether sending
// again could deliver the message twice.

/** Nothing reached the target, so the same send can be repeated once its
 * cause is resolved. */
export const NOT_SENT = "not_sent";
/** The message may have reached the target: read it before sending again. */
export const OUTCOME_UNKNOWN = "outcome_unknown";

const UNCLASSIFIED = "dure_send_failed";

/** A failed `dure send`: a stable code, the sentence it prints, what reached
 * the target (`deliveryState`), the backend failure behind it, and the
 * message tracking file that says what became of it, if any. */
export class SendFailure extends Error {
  constructor(code, message, { deliveryState = NOT_SENT, cause, receiptPath } = {}) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = "SendFailure";
    this.code = code;
    this.deliveryState = deliveryState;
    if (receiptPath !== undefined) this.receiptPath = receiptPath;
  }
}

/** A send its own arguments or input refuse, before any target is read. */
export function invalidSendArguments(message) {
  return new SendFailure("dure_send_invalid_arguments", message);
}

/** A Chat input key must also be valid for the app's input broker. */
export function requireChatInputKey(idempotencyKey) {
  if (typeof idempotencyKey !== "string" || !/^[A-Za-z0-9_.-]{1,128}$/.test(idempotencyKey)) {
    throw invalidSendArguments("--idempotency-key must contain 1–128 letters, digits, dots, underscores or hyphens.");
  }
}

/** A send to a target that cannot take input the way it was sent now; a
 * backend failure behind that (`cause`), such as a wake whose answer was lost
 * or refused, tells it from a target the backend's own answer shows not
 * running. */
export function sendTargetUnavailable(message, { cause } = {}) {
  return new SendFailure("dure_send_target_unavailable", message, { cause });
}

/** What a peer that writes input (Hmux, the app's input broker) says it
 * wrote: only its `not_written` proves nothing reached the target. */
export function peerDeliveryState(state) {
  return state === "not_written" ? NOT_SENT : OUTCOME_UNKNOWN;
}

/** `error` as the failure it reports. One that no send path stated may have
 * happened after a write, so its outcome is unknown. */
export function sendFailureOf(error) {
  if (error instanceof SendFailure) return error;
  const message = error instanceof Error ? error.message : String(error);
  const code = validTransportToken(error?.code) ? error.code : UNCLASSIFIED;
  return new SendFailure(code, message, { deliveryState: OUTCOME_UNKNOWN, cause: error });
}

/** The backend failure behind a send failure, as other backend commands
 * report one: a backend request's own error, or one a backend command already
 * reported that way (backendRequestFailure), such as a runtime wake's, of
 * which only its code, sentence and refusal are kept. Anything else is no
 * backend's failure, and is not reported. */
function backendCause(cause) {
  if (isBackendRequestError(cause)) return backendRequestFailure(cause);
  if (cause === null || typeof cause !== "object" || cause instanceof Error ||
      !validTransportToken(cause.code) || typeof cause.message !== "string") return undefined;
  const { code, message, remoteCode, disposition, limitResetsAtMs } = cause;
  return { code, message, ...(validTransportToken(remoteCode) ? { remoteCode } : {}),
    ...(validTransportToken(disposition) ? { disposition } : {}),
    ...(Number.isSafeInteger(limitResetsAtMs) ? { limitResetsAtMs } : {}) };
}

/** The dure.send/v1 report of a failed send. A backend failure behind it is
 * `cause` (backendCause): its `disposition` retry_same says the backend
 * expects the same request to succeed later. A kept tracking file is
 * `receiptPath`, for dure wait --message. */
export function sendFailureReport(error) {
  const failure = sendFailureOf(error);
  const cause = backendCause(failure.cause);
  return {
    apiVersion: "dure.send/v1", ok: false,
    error: { code: failure.code, message: failure.message, deliveryState: failure.deliveryState,
      ...(cause ? { cause } : {}), ...(failure.receiptPath ? { receiptPath: failure.receiptPath } : {}) },
  };
}

/** Ends a failed send through `fail`, which prints the sentence and sets the
 * exit status. A failure `fail` already printed passes through. */
export function reportSendFailure(error, { json, fail, stdout = process.stdout }) {
  if (error instanceof CommandExit) throw error;
  const report = sendFailureReport(error);
  if (json) stdout.write(`${JSON.stringify(report)}\n`);
  return fail(report.error.message);
}

/** What send says of an option it doesn't know. `--to` is what an agent
 * reaches for first; where the recipient is the first word
 * (`recipientFirst`), that is said. */
export function unknownSendFlag(flag, flags, recipientFirst) {
  if (recipientFirst && flag.split("=")[0] === "--to") {
    return 'dure send takes no --to: the recipient is the first word, as in dure send worker "text". ' +
      "To send --to as text, put it after --. Nothing was sent.";
  }
  return unknownMessageFlag(flag, flags, "message");
}
