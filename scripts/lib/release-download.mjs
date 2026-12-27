// The release script's read-only downloads, and the waits it can shorten in a test.
import fs from "node:fs";

export const sleep = (milliseconds) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, milliseconds);
// Waits are configurable only so fixtures need not spend real time on them.
export function duration(name, fallback) {
  const source = process.env[name];
  if (source === undefined || source === "") return fallback;
  const value = Number(source);
  if (!Number.isSafeInteger(value) || value < 0)
    throw new Error(`${name} must be a nonnegative integer`);
  return value;
}

const DOWNLOAD_ATTEMPTS = 3;
// gh reports Go network errors and HTTP status lines; curl reports exit codes.
const TRANSPORT_FAILURE =
  /operation timed out|i\/o timeout|TLS handshake timeout|connection (?:reset|refused)|broken pipe|unexpected EOF|context deadline exceeded|Client\.Timeout|no such host|stream error|GOAWAY|HTTP (?:429|5\d\d)\b|returned error:? (?:429|5\d\d)\b/i;
const CURL_TRANSPORT_EXIT = new Set([5, 6, 7, 16, 18, 28, 35, 52, 55, 56, 92]);

/** Repeat a read-only download after a transport failure only. `reset`
 * restores an empty destination first, so each attempt yields complete files
 * for the unchanged comparison that follows. `fetch` gets the options that
 * end an attempt: neither gh nor curl gives up on a connection that stays open
 * and sends nothing, and v0.3.53's check waited over 13 hours on one. */
export function download(label, fetch, { reset = () => {}, curl = false } = {}) {
  const delay = duration("DURE_RELEASE_DOWNLOAD_RETRY_MS", 5_000);
  // A whole check, with every download in it, takes about 10 minutes.
  const limit = {
    timeout: duration("DURE_RELEASE_DOWNLOAD_LIMIT_MS", 15 * 60_000),
    killSignal: "SIGKILL",
  };
  for (let attempt = 1; ; attempt++) {
    reset();
    try {
      return fetch(limit);
    } catch (error) {
      const transport =
        error.code === "ETIMEDOUT" ||
        (curl && CURL_TRANSPORT_EXIT.has(error.status)) ||
        TRANSPORT_FAILURE.test(String(error.stderr ?? ""));
      if (!transport || attempt === DOWNLOAD_ATTEMPTS) throw error;
      console.warn(
        `${label}: transport failure on attempt ${attempt} of ${DOWNLOAD_ATTEMPTS}; retrying`,
      );
      sleep(delay * 2 ** (attempt - 1));
    }
  }
}

/** Leaves `directory` there and empty. */
export const emptyDirectory = (directory) => () => {
  fs.rmSync(directory, { recursive: true, force: true });
  fs.mkdirSync(directory);
};
