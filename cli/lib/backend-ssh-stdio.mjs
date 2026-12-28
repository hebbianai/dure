import { spawn } from "./program-launch.mjs";
import { isReadable } from "node:stream";

export { exchangeCommandStdio as exchangeSshStdio };

const LOGIN_DENIED = Buffer.from("Permission denied (");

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
    let child;
    let failure;
    let stdoutSize = 0;
    let stderrSize = 0;
    let matched = 0;
    const stdout = [];
    const sensitive = clearResponse ? Buffer.alloc(maxResponseBytes) : null;
    const stop = (kind) => {
      if (failure) return;
      failure = kind;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      if (child && child.exitCode === null && child.signalCode === null) {
        child.kill("SIGKILL");
      }
    };
    const onAbort = () => stop("aborted");
    const timer = setTimeout(() => stop("timeout"), deadlineMs);
    signal?.addEventListener("abort", onAbort, { once: true });
    const finish = (code, closeSignal) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      if (sensitive && (failure || code !== 0)) sensitive.fill(0);
      resolve({
        kind: failure ?? (code === 0 ? "success" : "nonzero"),
        ...(failure ? {} : { code, signal: closeSignal }),
        ...(!failure && code === 255 && matched === LOGIN_DENIED.length && { loginDenied: true }),
        stdout: sensitive?.subarray(0, stdoutSize) ?? Buffer.concat(stdout),
      });
    };
    try {
      child = spawnProcess(argv[0], argv.slice(1), {
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
        ...(environment && { env: environment }),
      });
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
        // Keep only the length of the matched prefix across reads.
        for (const byte of chunk) {
          if (matched === LOGIN_DENIED.length) break;
          matched = byte === LOGIN_DENIED[matched] ? matched + 1 : Number(byte === LOGIN_DENIED[0]);
        }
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
