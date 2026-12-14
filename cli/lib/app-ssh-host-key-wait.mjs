// `dure client host key <APP_SSH_HOST_ID> --wait`: waits for the person's
// answer on the Dure app's card about a Host's key. Each poll reads the ask and
// the keys Dure accepted from the app's own files, through its control server;
// nothing dials the server or answers the card. Once it sees the card, the
// wait follows it by its known_hosts name, which Hosts under that name share.

import { AppControlClientError } from "./app-control-client.mjs";
import { invalidRequest } from "./client-command-tail.mjs";

/** How long `--wait` waits by default, as `dure wait` does. */
const KEY_WAIT_DEFAULT_SECONDS = 600;
const KEY_WAIT_MAX_SECONDS = 86_400;
const POLL_MS = 1_000;
const FINGERPRINT = /^SHA256:[A-Za-z0-9+/]{43}$/;

/** What a wait came to, with its exit code. */
const EXIT_CODES = Object.freeze({
  accepted: 0, trusted: 0, declined: 1, changed: 1, ended: 1, none: 1, timedOut: 124,
});

/** `--timeout SECONDS` for `--wait`, in milliseconds. */
export function keyWaitTimeoutMs(value) {
  if (value === undefined) return KEY_WAIT_DEFAULT_SECONDS * 1_000;
  if (!/^(0|[1-9][0-9]*)$/.test(value) || Number(value) > KEY_WAIT_MAX_SECONDS) {
    throw invalidRequest(`--timeout takes whole seconds from 0 to ${KEY_WAIT_MAX_SECONDS}.`);
  }
  return Number(value) * 1_000;
}

const text = (value) => typeof value === "string" && value.length > 0 && value.length <= 4_096;

/** The app's answer for `hostId`, or a refusal where it can't be read: a
 * wait must never take an answer it can't read for no card. */
function readAnswer(payload, hostId) {
  const ask = payload?.ask;
  const askRead = ask === null || (ask && text(ask.name) && text(ask.keyType)
    && FINGERPRINT.test(ask.fingerprint) && ["waiting", "declined"].includes(ask.state) && text(ask.since));
  const accepted = payload?.accepted;
  const acceptedRead = Array.isArray(accepted) && accepted.every((key) => key && text(key.name)
    && text(key.keyType) && FINGERPRINT.test(key.fingerprint) && text(key.via) && text(key.at));
  const changed = payload?.changed;
  const changedRead = Array.isArray(changed) && changed.every((fingerprint) => FINGERPRINT.test(fingerprint));
  if (payload?.ok !== true || payload.hostId !== hostId || !askRead || !acceptedRead || !changedRead) {
    throw new AppControlClientError("client_response_invalid", "The Dure app's answer about the host's key can't be read.");
  }
  return { ask, accepted, changed };
}

/** What the answer says, given the fingerprints `seen` waiting on the card
 * so far, or null while the card still waits. A key seen on the card and on
 * file is the person's answer, whatever ask still stands. */
export function keyWaitOutcome({ ask, accepted, changed }, seen) {
  const answered = accepted.find((key) => seen.has(key.fingerprint));
  if (answered) return { outcome: "accepted", key: answered };
  if (ask?.state === "waiting") return null;
  if (ask?.state === "declined") return { outcome: "declined", ask };
  if (seen.size > 0) return { outcome: "ended" };
  if (accepted.length === 0) return { outcome: "none" };
  return changed.length > 0
    ? { outcome: "changed", key: accepted.at(-1), refused: changed }
    : { outcome: "trusted", key: accepted.at(-1) };
}

const sleepFor = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** One poll's own bound: the time left, within what a request may take. */
const pollTimeoutMs = (left) => Math.min(REQUEST_MAX_MS, Math.max(REQUEST_MIN_MS, Math.ceil(left)));
const REQUEST_MIN_MS = 1_000;
const REQUEST_MAX_MS = 60_000;

/** Waits on the card for `command.body.hostId`'s key. `request({ body,
 * timeoutMs })` reads the app's answer once. A poll the app is too busy to
 * answer in time reads nothing: the wait goes on until its own end. */
export async function waitForHostKey(command, { request, now = Date.now, sleep = sleepFor }) {
  const hostId = command.body.hostId;
  const started = now();
  const seen = new Set();
  let last = null;
  for (;;) {
    const body = last ? { hostId, name: last.name } : { hostId };
    let outcome = null;
    try {
      const answer = readAnswer(await request({ body, timeoutMs: pollTimeoutMs(command.wait.timeoutMs - (now() - started)) }), hostId);
      if (answer.ask?.state === "waiting") {
        seen.add(answer.ask.fingerprint);
        last = answer.ask;
      }
      outcome = keyWaitOutcome(answer, seen);
    } catch (error) {
      if (error?.code !== "client_request_timeout") throw error;
    }
    const waitedMs = now() - started;
    const left = command.wait.timeoutMs - waitedMs;
    if (outcome || left <= 0) {
      return {
        kind: "dure.client_host.key_wait",
        action: "key",
        host: { id: hostId },
        wait: { ...(outcome ?? { outcome: "timedOut", ask: last }), waitedMs },
      };
    }
    await sleep(Math.min(POLL_MS, left));
  }
}

export const keyWaitExitCode = (report) => EXIT_CODES[report.wait.outcome] ?? 1;

/** Text from the app, on one terminal line. */
const printable = (value) => String(value).replace(/[\u0000-\u001f\u007f-\u009f]/g, " ");

/** The wait's report as text. */
export function formatKeyWait({ host, wait }) {
  const id = printable(host.id);
  const key = (of) => `${printable(of.keyType)} ${printable(of.fingerprint)}`;
  switch (wait.outcome) {
    case "accepted":
      return `✓ The person accepted ${key(wait.key)} for SSH host ${id} in the Dure app.`;
    case "trusted":
      return `✓ No card waits for SSH host ${id}: Dure already trusts ${key(wait.key)} for it, ` +
        `${wait.key.via === "app" ? "accepted in the app" : "taken from --fingerprint"} at ${printable(wait.key.at)}.`;
    case "changed":
      return `✗ Dure holds ${key(wait.key)} it accepted for SSH host ${id}, but refused another key its server ` +
        `showed since as changed (${wait.refused.map(printable).join(", ")}). Only whoever runs the server can say ` +
        `whether its key changed. dure client host key ${id} checks it again.`;
    case "declined":
      return `✗ The person declined ${key(wait.ask)} for SSH host ${id} in the Dure app. ` +
        "Only they can ask again, from the host's row.";
    case "ended":
      return `✗ The card for SSH host ${id} closed without Dure accepting the key: the host was removed ` +
        "or now dials another address, or a later check found its key trusted or changed. " +
        `dure client host key ${id} checks it again.`;
    case "none":
      return `✗ No card waits for SSH host ${id}, and Dure has accepted no key for it. ` +
        `dure client host key ${id} checks its key; an unknown one asks the person on a card.`;
    default:
      return wait.ask
        ? `… The card for SSH host ${id} still waits after ${Math.round(wait.waitedMs / 1_000)} s ` +
          `(${key(wait.ask)}). Run this again to keep waiting.`
        : `… The Dure app did not answer about SSH host ${id}'s card within ${Math.round(wait.waitedMs / 1_000)} s. ` +
          "Run this again to keep waiting.";
  }
}
