// The desktop app's own account of its local API listener. The app serves it
// in /ping while it listens, and writes it to server.json once it has given up
// restarting the listener. Counts are null where the OS does not report them.
const LOCAL_API_STATES = Object.freeze(["serving", "failed"]);
const MAX_LOCAL_API_REASON_LENGTH = 512;
const CONTROL = /[\u0000-\u001f\u007f]/;

const isCount = (value) => Number.isInteger(value) && value >= 0 && value <= 0xffff_ffff;
const isOptionalCount = (value) => value === null || isCount(value);

function parseFailure(value) {
  if (value === null) return null;
  if (!value || !Number.isSafeInteger(value.atUnixMs) || value.atUnixMs < 0 ||
      typeof value.reason !== "string" || value.reason.length < 1 ||
      value.reason.length > MAX_LOCAL_API_REASON_LENGTH || CONTROL.test(value.reason) ||
      !isOptionalCount(value.openDescriptors) || !isOptionalCount(value.threads)) return undefined;
  return { atUnixMs: value.atUnixMs, reason: value.reason,
    openDescriptors: value.openDescriptors, threads: value.threads };
}

export function parseLocalApiHealth(value) {
  if (!value || !LOCAL_API_STATES.includes(value.state) || !isCount(value.restarts) ||
      !isCount(value.consecutiveFailures)) return null;
  const lastFailure = parseFailure(value.lastFailure);
  if (lastFailure === undefined) return null;
  return { state: value.state, restarts: value.restarts,
    consecutiveFailures: value.consecutiveFailures, lastFailure };
}
