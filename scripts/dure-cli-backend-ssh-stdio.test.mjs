import { EventEmitter } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, expect, it, vi } from "vitest";
import { exchangeSshBackendRequest } from "../cli/lib/backend-transport.mjs";

const cleanups = [];
afterEach(() => {
  vi.useRealTimers();
  for (const clean of cleanups.splice(0).reverse()) clean();
});

it.each(["aborted", "output_limit", "unavailable", "timeout"])(
  "waits for the SSH child to close after %s before releasing its owner",
  async (kind) => {
    vi.useFakeTimers();
    const child = new EventEmitter();
    child.stdout = new PassThrough();
    child.stderr = new PassThrough();
    child.stdin = new PassThrough();
    child.exitCode = null;
    child.signalCode = null;
    child.kill = vi.fn();
    const abort = new AbortController();
    let released = false;
    const pending = exchangeSshBackendRequest(["ssh"], Buffer.from("{}\n"), {
      deadlineMs: 1000,
      maxResponseBytes: 4,
      signal: abort.signal,
      spawnProcess: () => child,
    }).finally(() => {
      released = true;
    });
    if (kind === "aborted") abort.abort();
    else if (kind === "output_limit") child.stdout.write("oversize");
    else if (kind === "unavailable")
      child.emit("error", new Error("owned fixture failure"));
    else await vi.advanceTimersByTimeAsync(1000);
    await Promise.resolve();
    expect(child.kill).toHaveBeenCalledExactlyOnceWith("SIGKILL");
    expect(released).toBe(false);
    child.emit("exit", null, "SIGKILL");
    await Promise.resolve();
    expect(released).toBe(false);
    child.emit("close", null, "SIGKILL");
    expect((await pending).kind).toBe(kind);
    expect(released).toBe(true);
  },
);

it("tells each piece of the answer as it comes, and the whole of it at the end", async () => {
  const child = Object.assign(new EventEmitter(), {
    stdout: new PassThrough(), stderr: new PassThrough(), stdin: new PassThrough(), exitCode: null, signalCode: null, kill: vi.fn(),
  });
  const heard = [];
  const pending = exchangeSshBackendRequest(["ssh"], Buffer.from("x"), {
    deadlineMs: 1000, spawnProcess: () => child, onStdout: (chunk) => heard.push(chunk.toString()),
  });
  child.stdout.emit("data", Buffer.from("one\n"));
  expect(heard).toEqual(["one\n"]);
  child.stdout.emit("data", Buffer.from("two\n"));
  child.emit("close", 0, null);
  expect((await pending).stdout.toString()).toBe("one\ntwo\n");
  expect(heard).toEqual(["one\n", "two\n"]);
});

it.skipIf(process.platform === "win32")(
  "kills both real child and grandchild process group on timeout",
  async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-ssh-stdio-"));
    cleanups.push(() => rmSync(root, { recursive: true, force: true }));
    const gcPidFile = join(root, "gc.pid");
    const script = join(root, "parent.mjs");
    writeFileSync(
      script,
      `
        import { spawn } from "node:child_process";
        import { writeFileSync } from "node:fs";
        const gc = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
        writeFileSync(${JSON.stringify(gcPidFile)}, String(gc.pid));
        setInterval(() => {}, 1000);
      `,
    );
    const pending = exchangeSshBackendRequest([process.execPath, script], Buffer.from("{}\n"), {
      deadlineMs: 400,
    });
    const deadline = Date.now() + 5_000;
    while (!existsSync(gcPidFile) && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    const gcPid = Number(readFileSync(gcPidFile, "utf8"));
    cleanups.push(() => {
      try {
        process.kill(gcPid, "SIGKILL");
      } catch {}
    });
    const result = await pending;
    expect(result.kind).toBe("timeout");
    const exitDeadline = Date.now() + 2_000;
    let alive = true;
    while (alive && Date.now() < exitDeadline) {
      try {
        process.kill(gcPid, 0);
        await new Promise((resolve) => setTimeout(resolve, 20));
      } catch {
        alive = false;
      }
    }
    expect(alive).toBe(false);
  },
  10_000,
);
