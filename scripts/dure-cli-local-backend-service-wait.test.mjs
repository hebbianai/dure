import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import {
  openStartReport,
  spawnService,
  startedProcess,
  untilServiceReady,
} from "../cli/lib/local-backend-service-wait.mjs";

/** The status `serve` exits with when its generation already runs (#2119).
 * Must equal cli/lib/service-generation-running-status.json. */
const GENERATION_RUNNING_STATUS = 4;

// The wait on a clock that each poll advances, for a process that runs until
// `exitsAtMs`, exits with `exitStatus` when it does, and a service that answers
// from `answersAtMs`.
async function joins({ exitsAtMs, answersAtMs, exitStatus = null }) {
  let nowMs = 0;
  const clock = {
    platform: "linux",
    now: () => nowMs,
    sleep: async (durationMs) => {
      nowMs += durationMs;
    },
  };
  const service = await untilServiceReady(
    {
      running: () => nowMs < exitsAtMs,
      exitStatus: () => (nowMs < exitsAtMs ? null : exitStatus),
    },
    async () => (nowMs >= answersAtMs ? "service" : null),
    clock,
  );
  return service === "service";
}

describe("waiting for a service the CLI started (#1976)", () => {
  it.each([
    ["a running process answers after 4 s", Infinity, 4_100, true],
    ["a running process answers just before 15 s", Infinity, 14_900, true],
    ["a running process answers after 15 s", Infinity, 15_100, false],
    ["a process that exits at once leaves 4 s", 0, 3_900, true],
    ["a process that exits at once leaves no more", 0, 4_100, false],
    ["an owner answers within 4 s of a later exit", 5_000, 8_900, true],
    ["an owner answers more than 4 s after a later exit", 5_000, 9_100, false],
    ["15 s stays the bound after a late exit", 14_000, 15_100, false],
  ])("%s", async (_, exitsAtMs, answersAtMs, joined) => {
    expect(await joins({ exitsAtMs, answersAtMs })).toBe(joined);
  });

  // A serve that lost its generation's lock exits with its own status, so the
  // owner it lost to gets the whole 15 s cap, not 4 s (#2119).
  it("waits to the 15 s cap after a serve exits because its generation runs", async () => {
    const exitsAtMs = 0;
    const exitStatus = GENERATION_RUNNING_STATUS;
    expect(await joins({ exitsAtMs, exitStatus, answersAtMs: 14_900 })).toBe(true);
    expect(await joins({ exitsAtMs, exitStatus, answersAtMs: 15_100 })).toBe(false);
  });

  // Spawned as local-backend.mjs starts a service: detached and unref'd.
  it("sees a started process stop when it exits", async () => {
    const child = spawn(process.execPath, ["-e", ""], { detached: true, stdio: "ignore" });
    const started = startedProcess(child);
    child.unref();
    expect(started.running()).toBe(true);
    await new Promise((resolve) => child.once("exit", resolve));
    expect(started.running()).toBe(false);
  });

  it("reports the real exit status of a started process", async () => {
    const child = spawn(process.execPath, ["-e", `process.exit(${GENERATION_RUNNING_STATUS})`], {
      detached: true,
      stdio: "ignore",
    });
    const started = startedProcess(child);
    child.unref();
    expect(started.exitStatus()).toBe(null);
    await new Promise((resolve) => child.once("exit", resolve));
    expect(started.exitStatus()).toBe(GENERATION_RUNNING_STATUS);
  });

  // The real path: a child's exit status reaches the wait through startedProcess,
  // with the clock advanced by hand so only the process is real.
  it("waits to the 15 s cap for a real serve that exits with the generation-running status", async () => {
    async function joinsAfterRealExit(answersAtMs) {
      const child = spawn(process.execPath, ["-e", `process.exit(${GENERATION_RUNNING_STATUS})`], {
        detached: true,
        stdio: "ignore",
      });
      const started = startedProcess(child);
      child.unref();
      let nowMs = 0;
      const clock = {
        platform: "linux",
        now: () => nowMs,
        sleep: async (durationMs) => {
          if (child.exitCode === null && child.signalCode === null) {
            await new Promise((resolve) => child.once("exit", resolve));
          }
          nowMs += durationMs;
        },
      };
      const service = await untilServiceReady(
        started,
        async () => (nowMs >= answersAtMs ? "service" : null),
        clock,
      );
      return service === "service";
    }
    expect(await joinsAfterRealExit(14_900)).toBe(true);
    expect(await joinsAfterRealExit(15_100)).toBe(false);
  });

  // The status and stderr of a service that exits at once, as the CLI reads them.
  async function failureOf(said, status = 1) {
    const report = openStartReport();
    const child = spawn(
      process.execPath,
      ["-e", "process.stderr.write(process.argv[1]); process.exitCode = Number(process.argv[2])", said, String(status)],
      { detached: true, stdio: ["ignore", "ignore", report.fd] },
    );
    const started = startedProcess(child, report);
    expect(started.startFailure()).toBe(null);
    await new Promise((resolve) => child.once("exit", resolve));
    return started.startFailure();
  }

  it("reads why a service could not start (#4085)", async () => {
    expect(await failureOf("a warning\ndure-control-plane: the store is\u0007a link\n")).toBe("the store is a link");
    expect(await failureOf(`dure-control-plane: ${"x".repeat(900)}\n`)).toHaveLength(300);
    expect(await failureOf("something else\n")).toBe(null);
    expect(await failureOf("")).toBe(null);
    expect(await failureOf("dure-control-plane: it already runs\n", GENERATION_RUNNING_STATUS)).toBe(null);
  });

  it("goes on without a report where none can be made", () => {
    expect(openStartReport("/nowhere/at/all")).toBe(null);
  });

  it("says why instead of asking for a retry", () => {
    expect(new LocalBackendError("recovering", { startFailure: "the store is a link" }).message)
      .toBe("the local backend could not start: the store is a link");
    expect(new LocalBackendError("recovering", { startFailure: null }).message).toContain("retry this operation");
  });

  it("sees a process that could not start as stopped", async () => {
    const child = spawn("/nonexistent/dure-control-plane", [], { stdio: "ignore" });
    const started = startedProcess(child);
    await new Promise((resolve) => child.once("error", resolve));
    expect(started.running()).toBe(false);
  });
});

describe.skipIf(process.platform === "win32")("normal-priority Host service launcher (#4860)", () => {
  const cleanups = [];
  afterEach(async () => {
    for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  });

  async function listenUnixServer(onRequest) {
    const dir = mkdtempSync(join(tmpdir(), "dure-svc-launch-"));
    const socketPath = join(dir, "host-svc.sock");
    const server = createServer((socket) => {
      let buffer = "";
      socket.setEncoding("utf8");
      socket.on("data", (chunk) => {
        buffer += chunk;
        const newline = buffer.indexOf("\n");
        if (newline === -1) return;
        const request = JSON.parse(buffer.slice(0, newline));
        onRequest(request, socket);
      });
    });
    await new Promise((resolve, reject) => {
      server.once("error", reject);
      server.listen(socketPath, resolve);
    });
    cleanups.push(async () => {
      await new Promise((resolve) => server.close(resolve));
      rmSync(dir, { recursive: true, force: true });
    });
    return socketPath;
  }

  it("launches through the Host socket, reads stderr failures, and unlinks the report", async () => {
    let seenRequest = null;
    let seenStderrPath = null;
    const socketPath = await listenUnixServer((request, socket) => {
      seenRequest = request;
      seenStderrPath = request.stderrPath;
      writeFileSync(request.stderrPath, "dure-control-plane: simulated launch failure\n");
      socket.write(`${JSON.stringify({ schemaVersion: 1, ok: true, pid: 424242 })}\n`);
      setTimeout(() => {
        socket.write(`${JSON.stringify({ schemaVersion: 1, exited: 1 })}\n`);
      }, 20);
    });

    const started = await spawnService(
      "/fixture/dure-control-plane",
      ["serve", "--home", "/tmp/home"],
      { cwd: "/tmp", env: { PATH: "/usr/bin:/bin", EXAMPLE: "1" } },
      socketPath,
    );
    expect(seenRequest).toMatchObject({
      schemaVersion: 1,
      executable: "/fixture/dure-control-plane",
      argv: ["serve", "--home", "/tmp/home"],
      cwd: "/tmp",
      env: { PATH: "/usr/bin:/bin", EXAMPLE: "1" },
    });
    expect(typeof seenStderrPath).toBe("string");
    expect(started.processId).toBe(424242);
    expect(started.running()).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 80));
    expect(started.running()).toBe(false);
    expect(started.exitStatus()).toBe(1);
    expect(started.startFailure()).toBe("simulated launch failure");
    expect(existsSync(seenStderrPath)).toBe(false);
  });

  it("keeps running when the Host closes the socket without an exit notice and cleans up on closeReport", async () => {
    let seenStderrPath = null;
    const socketPath = await listenUnixServer((request, socket) => {
      seenStderrPath = request.stderrPath;
      socket.write(`${JSON.stringify({ schemaVersion: 1, ok: true, pid: 515151 })}\n`);
      socket.end();
    });

    const started = await spawnService(
      "/fixture/dure-control-plane",
      ["serve"],
      { env: { PATH: "/usr/bin:/bin" } },
      socketPath,
    );
    expect(started.processId).toBe(515151);
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(started.running()).toBe(true);
    expect(started.exitStatus()).toBe(null);
    expect(existsSync(seenStderrPath)).toBe(true);
    started.closeReport();
    expect(existsSync(seenStderrPath)).toBe(false);
  });

  it("handles start and immediate exit delivered in the same chunk", async () => {
    const socketPath = await listenUnixServer((_request, socket) => {
      socket.write(
        `${JSON.stringify({ schemaVersion: 1, ok: true, pid: 616161 })}\n${JSON.stringify({ schemaVersion: 1, exited: GENERATION_RUNNING_STATUS })}\n`,
      );
    });
    const started = await spawnService(
      "/fixture/dure-control-plane",
      ["serve"],
      { env: {} },
      socketPath,
    );
    expect(started.processId).toBe(616161);
    expect(started.running()).toBe(false);
    expect(started.exitStatus()).toBe(GENERATION_RUNNING_STATUS);
    expect(started.startFailure()).toBe(null);
  });

  it("falls back to direct spawn when the Host refuses or the socket is unreachable", async () => {
    const dir = mkdtempSync(join(tmpdir(), "dure-svc-fallback-"));
    cleanups.push(async () => rmSync(dir, { recursive: true, force: true }));
    const refusedSocket = await listenUnixServer((_request, socket) => {
      socket.write(`${JSON.stringify({ schemaVersion: 1, ok: false, error: "refused" })}\n`);
    });
    for (const [label, socketPath] of [
      ["refused", refusedSocket],
      ["missing", join(dir, "missing.sock")],
    ]) {
      const marker = join(dir, `${label}.txt`);
      const started = await spawnService(
        process.execPath,
        ["-e", `require("node:fs").writeFileSync(${JSON.stringify(marker)}, "direct")`],
        { env: process.env },
        socketPath,
      );
      const deadline = Date.now() + 5_000;
      while (!existsSync(marker) && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 20));
      }
      expect(readFileSync(marker, "utf8")).toBe("direct");
      started.closeReport();
    }
  });
});
