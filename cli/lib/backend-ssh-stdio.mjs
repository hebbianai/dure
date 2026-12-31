import { spawn } from "./program-launch.mjs";
import { killOwnedChild, trackOwnedChild } from "./process-interrupt.mjs";
import { isReadable } from "node:stream";

export { exchangeCommandStdio as exchangeSshStdio };

// What ssh says when it ends before the server's command starts: the server
// took none of the keys offered, or showed none of the keys the profile pins.
const REFUSALS = [
  ["loginDenied", Buffer.from("Permission denied (")],
  ["loginDenied", Buffer.from("Too many authentication failures")],
  ["serverKeyRefused", Buffer.from("Host key verification failed.")],
];

/** Local gateways and SSH share the same bounded, cancellable child.
 * Settle only after close, so the connection can release its SSH material.
 * `input` is a Buffer or a readable stream, such as a large file range.
 * `onStdout(chunk)` hears what the command prints as it arrives, for an input
 * that answers it. */
export function exchangeCommandStdio(
  argv,
  input,
  { deadlineMs, maxResponseBytes, signal, onStdout, spawnProcess = spawn, environment, clearResponse },
) {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve({ kind: "aborted", stdout: Buffer.alloc(0) });
      return;
    }
    const grouped = spawnProcess === spawn && process.platform !== "win32";
    let child;
    let releaseChild;
    let failure;
    let stdoutSize = 0;
    let stderrSize = 0;
    const matched = REFUSALS.map(() => 0);
    let refused;
    const stdout = [];
    const sensitive = clearResponse ? Buffer.alloc(maxResponseBytes) : null;
    const stop = (kind) => {
      if (failure) return;
      failure = kind;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      killOwnedChild(child, grouped);
      if (isReadable(input) && child?.stdin) input.unpipe(child.stdin);
      child?.stdin?.destroy();
      child?.stdout?.destroy();
      child?.stderr?.destroy();
    };
    const onAbort = () => stop("aborted");
    const timer = setTimeout(() => stop("timeout"), deadlineMs);
    signal?.addEventListener("abort", onAbort, { once: true });
    const finish = (code, closeSignal) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      releaseChild?.();
      if (sensitive && (failure || code !== 0)) sensitive.fill(0);
      resolve({
        kind: failure ?? (code === 0 ? "success" : "nonzero"),
        ...(failure ? {} : { code, signal: closeSignal }),
        ...(!failure && code === 255 && refused && { [refused]: true }),
        stdout: sensitive?.subarray(0, stdoutSize) ?? Buffer.concat(stdout),
      });
    };
    try {
      child = spawnProcess(argv[0], argv.slice(1), {
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
        ...(grouped && { detached: true }),
        ...(environment && { env: environment }),
      });
      releaseChild = trackOwnedChild(child, grouped);
      child.stdout.on("data", (chunk) => {
        try {
          if (failure) return;
          if (stdoutSize + chunk.length > maxResponseBytes) return stop("output_limit");
          if (sensitive) chunk.copy(sensitive, stdoutSize);
          else stdout.push(Buffer.from(chunk));
          stdoutSize += chunk.length;
          onStdout?.(chunk);
        } finally {
          if (sensitive) chunk.fill(0);
        }
      });
      // Count stderr without retaining credentials or path diagnostics.
      child.stderr.on("data", (chunk) => {
        if (failure) return;
        stderrSize += chunk.byteLength;
        if (stderrSize > maxResponseBytes) return stop("output_limit");
        // Keep only the length of each matched prefix across reads.
        if (refused) return;
        refused = REFUSALS.find(([, phrase], index) => {
          for (const byte of chunk) {
            const prefix = matched[index];
            matched[index] = byte === phrase[prefix] ? prefix + 1 : Number(byte === phrase[0]);
            if (matched[index] === phrase.length) return true;
          }
          return false;
        })?.[0];
      });
      child.once("error", () => stop("unavailable"));
      child.once("close", finish);
      child.stdin.on("error", () => {});
      if (isReadable(input)) {
        input.once("error", () => stop("unavailable"));
        input.pipe(child.stdin);
      } else {
        child.stdin.end(input);
      }
    } catch {
      stop("unavailable");
      if (!child) finish();
    }
  });
}
