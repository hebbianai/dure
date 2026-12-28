import { spawn } from "./program-launch.mjs";
import { killOwnedChild, trackOwnedChild } from "./process-interrupt.mjs";

const DEFAULT_MAX_CAPTURE_BYTES = 1024 * 1024;

/** Run one argv in an owned process group (on Unix) without blocking the event
 * loop, tearing down the child and its descendants on timeout, abort, output
 * limit, parent signal, or exit. `env`, when given, replaces the inherited
 * environment. */
export function runBoundedCommand(
  argv,
  { env, maxCaptureBytes = DEFAULT_MAX_CAPTURE_BYTES, signal, timeoutMs } = {},
) {
  return new Promise((resolve) => {
    if (
      !Array.isArray(argv) ||
      typeof argv[0] !== "string" ||
      !argv[0] ||
      !Number.isFinite(timeoutMs) ||
      timeoutMs < 0 ||
      !Number.isFinite(maxCaptureBytes) ||
      maxCaptureBytes < 0
    ) {
      resolve({ kind: "unavailable", stdout: "", stderr: "" });
      return;
    }
    if (signal?.aborted) {
      resolve({ kind: "aborted", stdout: "", stderr: "" });
      return;
    }
    const grouped = process.platform !== "win32";
    let child;
    let releaseChild;
    let failure;
    let failureMessage;
    let settled = false;
    let stdoutBytes = 0;
    let stderrBytes = 0;
    const stdoutChunks = [];
    const stderrChunks = [];

    const settle = (result) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      releaseChild?.();
      resolve(result);
    };

    const stop = (kind, message) => {
      if (failure) return;
      failure = kind;
      failureMessage = message;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      killOwnedChild(child, grouped);
      child?.stdout?.destroy();
      child?.stderr?.destroy();
    };

    const onAbort = () => stop("aborted");
    const timer = setTimeout(() => stop("timeout"), Math.max(1, Math.floor(timeoutMs)));
    signal?.addEventListener("abort", onAbort, { once: true });

    try {
      child = spawn(argv[0], argv.slice(1), {
        ...(env ? { env } : {}),
        detached: grouped,
        stdio: ["ignore", "pipe", "pipe"],
        windowsHide: true,
      });
      releaseChild = trackOwnedChild(child, grouped);
      child.stdout.on("data", (chunk) => {
        if (failure) return;
        if (stdoutBytes + chunk.byteLength > maxCaptureBytes) {
          stop("output_limit");
          return;
        }
        stdoutBytes += chunk.byteLength;
        stdoutChunks.push(Buffer.from(chunk));
      });
      child.stderr.on("data", (chunk) => {
        if (failure) return;
        if (stderrBytes + chunk.byteLength > maxCaptureBytes) {
          stop("output_limit");
          return;
        }
        stderrBytes += chunk.byteLength;
        stderrChunks.push(Buffer.from(chunk));
      });
      child.once("error", (error) => {
        const message = error instanceof Error ? error.message : String(error);
        if (!child.pid) {
          settle({ kind: "unavailable", message, stdout: "", stderr: "" });
          return;
        }
        stop("unavailable", message);
      });
      child.once("close", (code, closeSignal) => {
        const stdout = Buffer.concat(stdoutChunks).toString("utf8");
        const stderr = Buffer.concat(stderrChunks).toString("utf8");
        if (failure) {
          settle({
            kind: failure,
            ...(failureMessage ? { message: failureMessage } : {}),
            stdout,
            stderr,
          });
          return;
        }
        if (closeSignal) {
          settle({ kind: "nonzero", signal: closeSignal, stdout, stderr });
          return;
        }
        if (code !== 0) {
          settle({ kind: "nonzero", code: code ?? 1, stdout, stderr });
          return;
        }
        settle({ kind: "success", stdout, stderr });
      });
    } catch (error) {
      if (error?.name === "AbortError" || error?.code === "ABORT_ERR") {
        settle({ kind: "aborted", stdout: "", stderr: "" });
        return;
      }
      settle({
        kind: "unavailable",
        message: error instanceof Error ? error.message : String(error),
        stdout: "",
        stderr: "",
      });
    }
  });
}
