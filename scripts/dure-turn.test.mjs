import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { chmodSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import {
  formatTurnDuration,
  formatTurnList,
  formatWaitLine,
  HEAVY_TURN_CAPABILITY,
  parseTurnCommand,
  runTurnChild,
  runTurnCommand,
} from "../cli/lib/turn-command.mjs";

const DURE_CLI = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const TEMP_DIRS = [];

function tempDir() {
  const dir = mkdtempSync(join(tmpdir(), "dure-turn-test-"));
  TEMP_DIRS.push(dir);
  return dir;
}

afterEach(() => {
  while (TEMP_DIRS.length > 0) {
    rmSync(TEMP_DIRS.pop(), { recursive: true, force: true });
  }
});

/** Minimal in-process Unix-socket turn server implementing the heavy_turn.v1 wire protocol. */
async function startFixtureTurnServer({
  limit = 1,
  defaultLimit = 2,
  generation = "local-v1-11111111111111111111111111111111",
} = {}) {
  const dir = tempDir();
  const socketPath = join(dir, "cp.sock");
  const capabilities = ["backend.connection.persistent", HEAVY_TURN_CAPABILITY];

  let seq = 0;
  let configuredLimit = limit;
  const running = [];
  const waiting = [];
  const sockets = new Set();

  const backendHeader = () => ({
    id: "dure-local",
    generation,
    protocol: { major: 1, minor: 0 },
    capabilities,
    observedAtMs: Date.now(),
  });

  const promote = () => {
    const cap = configuredLimit ?? defaultLimit;
    while (running.length < cap && waiting.length > 0) {
      const next = waiting.shift();
      if (next.socket.destroyed) continue;
      const entry = {
        turnId: next.turnId,
        holder: next.holder,
        command: next.command,
        enqueuedAtMs: next.enqueuedAtMs,
        startedAtMs: Date.now(),
      };
      running.push(entry);
      const frame = {
        schemaVersion: 1,
        apiVersion: "dure.backend-transport/v1",
        kind: "dure.backend.event",
        backend: backendHeader(),
        event: {
          schemaVersion: 1,
          topic: "heavy_turn.granted",
          subscriptionRequestId: next.requestId,
          turnId: next.turnId,
        },
      };
      next.socket.write(`${JSON.stringify(frame)}\n`);
    }
  };

  let closing = false;
  const release = (turnId) => {
    const rIdx = running.findIndex((item) => item.turnId === turnId);
    if (rIdx >= 0) running.splice(rIdx, 1);
    const wIdx = waiting.findIndex((item) => item.turnId === turnId);
    if (wIdx >= 0) waiting.splice(wIdx, 1);
    if (!closing) promote();
  };

  const server = createServer((socket) => {
    sockets.add(socket);
    let buffer = "";
    let heldTurnId = null;

    socket.on("close", () => {
      sockets.delete(socket);
      if (heldTurnId) {
        const id = heldTurnId;
        heldTurnId = null;
        release(id);
      }
    });

    socket.on("data", (chunk) => {
      if (heldTurnId) return;
      buffer += chunk.toString("utf8");
      const newline = buffer.indexOf("\n");
      if (newline === -1) return;
      const req = JSON.parse(buffer.slice(0, newline));
      const reply = (result, closeAfter = false) => {
        const frame = {
          schemaVersion: 1,
          apiVersion: "dure.backend-transport/v1",
          kind: "dure.backend.response",
          requestId: req.requestId,
          backend: backendHeader(),
          result,
        };
        socket.write(`${JSON.stringify(frame)}\n`);
        if (closeAfter) socket.end();
      };

      if (req.operation === "heavy_turn.list") {
        const cap = configuredLimit ?? defaultLimit;
        reply({
          schemaVersion: 1,
          limit: cap,
          defaultLimit,
          configuredLimit,
          hardware: { logicalCores: 12, physicalMemoryBytes: 24 * 1024 ** 3 },
          running,
          waiting: waiting.map((item, idx) => ({
            turnId: item.turnId,
            holder: item.holder,
            command: item.command,
            enqueuedAtMs: item.enqueuedAtMs,
            position: idx + 1,
          })),
        }, true);
        return;
      }

      if (req.operation === "heavy_turn.configure") {
        configuredLimit = req.body.limit;
        promote();
        reply({
          schemaVersion: 1,
          limit: configuredLimit ?? defaultLimit,
          defaultLimit,
          configuredLimit,
          hardware: { logicalCores: 12, physicalMemoryBytes: 24 * 1024 ** 3 },
          runningCount: running.length,
          waitingCount: waiting.length,
        }, true);
        return;
      }

      if (req.operation === "heavy_turn.acquire") {
        const parent = req.body.parentTurnId;
        if (parent && running.some((item) => item.turnId === parent)) {
          reply({ schemaVersion: 1, state: "inherited", turnId: parent }, true);
          return;
        }
        seq += 1;
        const turnId = `turn-${seq}`;
        heldTurnId = turnId;
        const now = Date.now();
        const cap = configuredLimit ?? defaultLimit;
        if (waiting.length === 0 && running.length < cap) {
          running.push({
            turnId,
            holder: req.body.holder,
            command: req.body.command,
            enqueuedAtMs: now,
            startedAtMs: now,
          });
          reply({ schemaVersion: 1, state: "granted", turnId, limit: cap });
          return;
        }
        const aheadRunning = running.map((item) => ({ ...item }));
        const waitingAhead = waiting.length;
        waiting.push({
          turnId,
          requestId: req.requestId,
          holder: req.body.holder,
          command: req.body.command,
          enqueuedAtMs: now,
          socket,
        });
        reply({
          schemaVersion: 1,
          state: "waiting",
          turnId,
          position: waitingAhead + 1,
          ahead: aheadRunning.length + waitingAhead,
          limit: cap,
          running: aheadRunning,
          waitingCount: waiting.length,
        });
      }
    });
  });

  await new Promise((resolve) => server.listen(socketPath, resolve));
  chmodSync(socketPath, 0o600);

  const profile = {
    id: "local",
    default: true,
    transport: { kind: "local", endpoint: { kind: "unix_socket", path: socketPath } },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId: "dure-local",
      generation,
      protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
      capabilities,
    },
    deadlineMs: 10_000,
  };

  return {
    backend: { profile, transportOptions: {} },
    running,
    waiting,
    dropAllClients() {
      for (const socket of sockets) socket.destroy();
    },
    async close() {
      closing = true;
      for (const socket of sockets) socket.destroy();
      if (!server.listening) return;
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

describe("parseTurnCommand", () => {
  it("parses command after -- without touching child flags", () => {
    expect(parseTurnCommand(["--", "pnpm", "test", "--list", "--limit", "0", "--help"])).toEqual({
      action: "run",
      command: ["pnpm", "test", "--list", "--limit", "0", "--help"],
    });
  });

  it("parses command without -- starting at the first non-option word", () => {
    expect(parseTurnCommand(["cargo", "test", "--help"])).toEqual({
      action: "run",
      command: ["cargo", "test", "--help"],
    });
  });

  it("parses --list, --limit, --backend, --json, and help", () => {
    expect(parseTurnCommand(["--help"])).toEqual({ action: "help" });
    expect(parseTurnCommand(["help"])).toEqual({ action: "help" });
    expect(parseTurnCommand(["--list"])).toEqual({ action: "list", json: false, backend: undefined });
    expect(parseTurnCommand(["--list", "--json", "--backend", "box"])).toEqual({
      action: "list",
      json: true,
      backend: "box",
    });
    expect(parseTurnCommand(["--limit", "3"])).toEqual({
      action: "configure",
      limit: 3,
      json: false,
      backend: undefined,
    });
    expect(parseTurnCommand(["--limit=auto", "--json"])).toEqual({
      action: "configure",
      limit: null,
      json: true,
      backend: undefined,
    });
  });

  it("rejects invalid limits and option combinations", () => {
    expect(() => parseTurnCommand(["--limit"])).toThrow(/^--limit needs a number \(1-64\) or auto\.$/u);
    for (const bad of [
      [],
      ["--"],
      ["--limit", "0"],
      ["--limit", "65"],
      ["--limit", "-2"],
      ["--limit", "abc"],
      ["--list", "--limit", "2"],
      ["--list", "--", "pnpm", "test"],
      ["--limit", "2", "--", "pnpm", "test"],
      ["--json", "--", "pnpm", "test"],
      ["--backend", "box", "--", "pnpm", "test"],
      ["--unknown", "echo"],
    ]) {
      expect(() => parseTurnCommand(bad)).toThrow(/dure turn/u);
    }
  });
});

describe("turn formatting", () => {
  it("formats elapsed durations with compactDuration units and wait lines as one line", () => {
    expect(formatTurnDuration(400)).toBe("0 sec");
    expect(formatTurnDuration(15_000)).toBe("15 sec");
    expect(formatTurnDuration(125_000)).toBe("2 min");
    expect(formatTurnDuration(3_660_000)).toBe("1 hr 1 min");

    const now = 1_000_000;
    expect(formatWaitLine({
      position: 1,
      ahead: 1,
      running: [{ holder: "worker-1", command: "pnpm test", startedAtMs: now - 125_000 }],
    }, now)).toBe("Waits for 1 other heavy command (2 min) — worker-1: pnpm test");

    expect(formatWaitLine({
      position: 2,
      ahead: 3,
      running: [
        { holder: "worker-1", command: "cargo test", startedAtMs: now - 180_000 },
        { holder: "worker-2", command: "pnpm test", startedAtMs: now - 30_000 },
      ],
    }, now)).toBe("Waits for 3 other heavy commands (3 min) — worker-1: cargo test, worker-2: pnpm test, 1 waiting ahead");
  });

  it("formats --list output for both idle and busy states", () => {
    const idle = formatTurnList({
      limit: 2,
      defaultLimit: 2,
      configuredLimit: null,
      hostBusy: false,
      hardware: { logicalCores: 12, physicalMemoryBytes: 24 * 1024 ** 3 },
      running: [],
      waiting: [],
    });
    expect(idle).toContain("Heavy commands at once: Auto (2 — 12 cores, 24 GiB memory)");
    expect(idle).toContain("No heavy commands running or waiting.");

    const now = 500_000;
    const busy = formatTurnList({
      limit: 1,
      defaultLimit: 2,
      configuredLimit: 1,
      hostBusy: false,
      hardware: { logicalCores: 12, physicalMemoryBytes: 24 * 1024 ** 3 },
      running: [{ holder: "worker-a", command: "cargo test", startedAtMs: now - 120_000 }],
      waiting: [{ position: 1, holder: "worker-b", command: "pnpm test", enqueuedAtMs: now - 15_000 }],
    }, now);
    expect(busy).toContain("Heavy commands at once: 1 (Auto is 2 — 12 cores, 24 GiB memory)");
    expect(busy).toContain("Running (1/1):");
    expect(busy).toContain("worker-a  cargo test  2 min");
    expect(busy).toContain("Waiting (1):");
    expect(busy).toContain("1. worker-b  pnpm test  15 sec");
  });
});

describe("dure turn end-to-end", () => {
  it("runs at once with one stderr line when no backend is running, preserving exit code and literal args", async () => {
    const out = { stdout: "", stderr: "" };
    const code = await runTurnCommand(
      ["--", process.execPath, "-e", "process.exit(Number(process.argv[1]))", "42"],
      {
        loadBackend: async () => null,
        stdout: (t) => { out.stdout += t; },
        stderr: (t) => { out.stderr += t; },
      },
    );
    expect(code).toBe(42);
    expect(out.stderr.trim().split("\n")).toHaveLength(1);
    expect(out.stderr.trim()).toBe("Dure isn't running, so this runs now.");
  });

  it("falls back cleanly when the backend lacks heavy_turn.v1", async () => {
    const out = { stderr: "" };
    const code = await runTurnCommand(["--", process.execPath, "-e", "process.exit(0)"], {
      loadBackend: async () => ({
        profile: { id: "local", expected: { capabilities: ["backend.connection.persistent"] } },
        transportOptions: {},
      }),
      stderr: (t) => { out.stderr += t; },
    });
    expect(code).toBe(0);
    expect(out.stderr.trim()).toBe("This Dure backend is older than dure turn, so this runs now.");
  });

  it("serializes heavy commands in FIFO order, prints one wait line, and allows nested turns without deadlock", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      const order = [];
      let releaseFirst;
      const firstStarted = new Promise((resolve) => {
        releaseFirst = resolve;
      });
      let finishFirst;
      const firstHold = new Promise((resolve) => {
        finishFirst = resolve;
      });

      const firstErr = [];
      const firstPromise = runTurnCommand(["--", "first-build"], {
        loadBackend: async () => fixture.backend,
        stderr: (t) => firstErr.push(t),
        runChild: async (_cmd, opts) => {
          order.push("first-start");
          releaseFirst();
          // Nested turn using DURE_TURN_ID must not deadlock when limit is 1.
          const nestedErr = [];
          const nestedCode = await runTurnCommand(["--", "nested-build"], {
            environment: opts.environment,
            loadBackend: async () => fixture.backend,
            stderr: (t) => nestedErr.push(t),
            runChild: async () => {
              order.push("nested-run");
              return 7;
            },
          });
          expect(nestedCode).toBe(7);
          expect(nestedErr).toEqual([]);
          await firstHold;
          order.push("first-end");
          return 0;
        },
      });

      await firstStarted;
      expect(firstErr).toEqual([]);

      const secondErr = [];
      const secondPromise = runTurnCommand(["--", "second-build"], {
        loadBackend: async () => fixture.backend,
        stderr: (t) => secondErr.push(t),
        runChild: async () => {
          order.push("second-run");
          return 0;
        },
      });

      // Wait until the second command is queued and has printed its one stderr line.
      const deadline = Date.now() + 3_000;
      while (secondErr.length === 0 && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      expect(secondErr.join("").trim().split("\n")).toHaveLength(1);
      expect(secondErr.join("")).toMatch(/^Waits for 1 other heavy command \(.+?\) — first-build/u);

      // List shows 1 running and 1 waiting.
      let listJson = "";
      expect(await runTurnCommand(["--list", "--json"], {
        loadBackend: async () => fixture.backend,
        stdout: (t) => { listJson += t; },
      })).toBe(0);
      const listed = JSON.parse(listJson);
      expect(listed.running).toHaveLength(1);
      expect(listed.waiting).toHaveLength(1);

      finishFirst();
      expect(await firstPromise).toBe(0);
      expect(await secondPromise).toBe(0);
      expect(order).toEqual(["first-start", "nested-run", "first-end", "second-run"]);
    } finally {
      await fixture.close();
    }
  });

  it("releases a turn immediately when its process is killed with SIGKILL", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      // Spawn a real separate Node process holding a turn on the fixture socket.
      // Its child reads stdin so closing stdin cleanly ends the child after SIGKILL.
      const holder = spawn(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `import { runTurnCommand } from ${JSON.stringify(fileURLToPath(new URL("../cli/lib/turn-command.mjs", import.meta.url)))};
           const backend = ${JSON.stringify(fixture.backend)};
           await runTurnCommand(["--", process.execPath, "-e", "process.stdin.resume(); process.stdin.on('end', () => process.exit(0)); setTimeout(() => process.exit(0), 10000);"], {
             loadBackend: async () => backend,
           });`,
        ],
        { stdio: ["pipe", "ignore", "ignore"] },
      );

      const waitRunning = Date.now() + 5_000;
      while (fixture.running.length === 0 && Date.now() < waitRunning) {
        await new Promise((resolve) => setTimeout(resolve, 20));
      }
      expect(fixture.running).toHaveLength(1);

      const secondErr = [];
      let secondRan = false;
      const secondPromise = runTurnCommand(["--", "after-kill"], {
        loadBackend: async () => fixture.backend,
        stderr: (t) => secondErr.push(t),
        runChild: async () => {
          secondRan = true;
          return 0;
        },
      });

      const waitQueued = Date.now() + 3_000;
      while (fixture.waiting.length === 0 && Date.now() < waitQueued) {
        await new Promise((resolve) => setTimeout(resolve, 20));
      }
      expect(fixture.waiting).toHaveLength(1);
      expect(secondRan).toBe(false);

      // Kill the holder hard with SIGKILL: the OS closes its socket and the waiter runs.
      holder.kill("SIGKILL");
      holder.stdin.end();
      await new Promise((resolve) => holder.once("close", resolve));

      expect(await secondPromise).toBe(0);
      expect(secondRan).toBe(true);
      const waitReleased = Date.now() + 3_000;
      while (fixture.running.length > 0 && Date.now() < waitReleased) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      expect(fixture.running).toHaveLength(0);
    } finally {
      await fixture.close();
    }
  });

  it("cancels waiting cleanly on SIGINT and does not stop a running command if the backend closes", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      let releaseFirst;
      const firstHeld = new Promise((resolve) => { releaseFirst = resolve; });
      let firstReadyResolve;
      const firstReady = new Promise((resolve) => {
        firstReadyResolve = resolve;
      });

      const firstPromise = runTurnCommand(["--", "long-build"], {
        loadBackend: async () => fixture.backend,
        runChild: async () => {
          firstReadyResolve();
          await firstHeld;
          return 0;
        },
      });
      await firstReady;

      const fakeSignals = new EventEmitter();
      const waitingPromise = runTurnCommand(["--", "cancelled-build"], {
        loadBackend: async () => fixture.backend,
        stderr: () => {},
        signals: fakeSignals,
        runChild: async () => {
          throw new Error("must not run after Ctrl+C while waiting");
        },
      });

      const waitQueued = Date.now() + 3_000;
      while (fixture.waiting.length === 0 && Date.now() < waitQueued) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      fakeSignals.emit("SIGINT", "SIGINT");
      expect(await waitingPromise).toBe(130);

      // Dropping the backend socket while the first command runs never stops it.
      fixture.dropAllClients();
      releaseFirst();
      expect(await firstPromise).toBe(0);
    } finally {
      await fixture.close();
    }
  });

  it("updates and resets the concurrency limit with --limit and exposes dure turn via dure.mjs", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1, defaultLimit: 2 });
    try {
      let out = "";
      expect(await runTurnCommand(["--limit", "4"], {
        resolveBackend: async () => fixture.backend,
        stdout: (t) => { out += t; },
      })).toBe(0);
      expect(out).toContain("Heavy commands at once set to 4");

      let resetOut = "";
      expect(await runTurnCommand(["--limit", "auto", "--json"], {
        resolveBackend: async () => fixture.backend,
        stdout: (t) => { resetOut += t; },
      })).toBe(0);
      const parsed = JSON.parse(resetOut);
      expect(parsed.configuredLimit).toBeNull();
      expect(parsed.limit).toBe(2);

      // Verify dure.mjs routes `dure turn --help` cleanly without a shell.
      const help = await new Promise((resolve) => {
        const child = spawn(process.execPath, [DURE_CLI, "turn", "--help"], {
          stdio: ["ignore", "pipe", "pipe"],
        });
        let stdout = "";
        child.stdout.on("data", (d) => { stdout += d; });
        child.once("close", (code) => resolve({ code, stdout }));
      });
      expect(help.code).toBe(0);
      expect(help.stdout).toContain("dure turn [--] <command>");
    } finally {
      await fixture.close();
    }
  });

  it("documents when to use dure turn in the Dure skill, guide, and turn topic", () => {
    const skill = readFileSync(new URL("../cli/skills/dure/SKILL.md", import.meta.url), "utf8");
    const guide = readFileSync(new URL("../cli/skills/dure/GUIDE.md", import.meta.url), "utf8");
    const topic = readFileSync(new URL("../cli/skills/dure/topics/turn.md", import.meta.url), "utf8");
    expect(skill).toContain("heavy builds and tests");
    expect(guide).toContain("dure turn --");
    expect(guide).toContain("dure turn --list");
    expect(guide).toContain("→ turn");
    expect(topic).toContain("dure turn -- pnpm test");
    expect(topic).toContain("dure turn --list");
    expect(topic).toContain("dure turn --limit");
  });

  it("formats --list and --limit errors cleanly in human and --json mode and passes takesChanges as second arg", async () => {
    const calls = [];
    const missing = new BackendProfileError("backend_profile_not_found");
    const out = { stdout: "", stderr: "" };
    expect(await runTurnCommand(["--list", "--backend", "missing"], {
      resolveBackend: async (opts, flags) => { calls.push([opts, flags]); return { error: missing }; },
      stdout: (t) => { out.stdout += t; },
      stderr: (t) => { out.stderr += t; },
    })).toBe(2);
    expect(calls[0]).toEqual([{ backendSpecified: true, backend: "missing" }, { takesChanges: false }]);
    expect(out.stderr).not.toContain("[object Object]");
    expect(out.stderr.trim().length).toBeGreaterThan(0);

    const jsonOut = { stdout: "", stderr: "" };
    expect(await runTurnCommand(["--limit", "3", "--json"], {
      resolveBackend: async (opts, flags) => { calls.push([opts, flags]); return { error: missing }; },
      stdout: (t) => { jsonOut.stdout += t; },
      stderr: (t) => { jsonOut.stderr += t; },
    })).toBe(2);
    expect(calls[1]).toEqual([{ backendSpecified: true, backend: "local" }, { takesChanges: true }]);
    const parsed = JSON.parse(jsonOut.stdout);
    expect(parsed.kind).toBe("dure.turn.error");
    expect(parsed.error.code).toBe("backend_profile_not_found");
    expect(jsonOut.stderr).toBe("");
  });

  it("retries transient backend_busy admission refusals on acquire instead of bypassing the queue", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      let attempts = 0;
      const errLines = [];
      const openWithBusyOnce = (profile, input, opts) => {
        attempts += 1;
        if (attempts === 1) {
          const req = JSON.parse(input.toString("utf8"));
          const busyFrame = Buffer.from(JSON.stringify({
            schemaVersion: 1,
            apiVersion: "dure.backend-transport/v1",
            kind: "dure.backend.error",
            requestId: req.requestId,
            backend: {
              id: profile.expected.backendId,
              generation: profile.expected.generation,
              protocol: { major: 1, minor: 0 },
              capabilities: profile.expected.capabilities,
              observedAtMs: Date.now(),
            },
            error: {
              code: "backend_busy",
              message: "backend request capacity is exhausted",
              details: { disposition: "retry_same" },
            },
          }));
          let sent = false;
          return {
            async nextFrame() {
              if (!sent) { sent = true; return { ok: true, line: busyFrame }; }
              return { ok: false, reason: "closed" };
            },
            close() {},
          };
        }
        return undefined;
      };
      // Wrap default openStream: return busy on attempt 1, then fall through to the real socket.
      const code = await runTurnCommand(["--", "retry-build"], {
        loadBackend: async () => fixture.backend,
        stderr: (t) => errLines.push(t),
        pause: async () => {},
        openStream: (profile, input, opts) => {
          const fake = openWithBusyOnce(profile, input, opts);
          if (fake) return fake;
          // Reuse real Unix socket via a second call to fixture by connecting directly.
          const socket = createConnection(profile.transport.endpoint.path);
          const frames = [], waiters = [];
          let buf = Buffer.alloc(0), closed = false;
          const settle = () => {
            while (waiters.length && (frames.length || closed)) {
              waiters.shift()(frames.length ? { ok: true, line: frames.shift() } : { ok: false, reason: "closed" });
            }
          };
          socket.on("connect", () => socket.write(input));
          socket.on("data", (chunk) => {
            buf = Buffer.concat([buf, chunk]);
            for (let nl; (nl = buf.indexOf(0x0a)) !== -1;) {
              frames.push(buf.subarray(0, nl));
              buf = buf.subarray(nl + 1);
            }
            settle();
          });
          socket.on("close", () => { closed = true; settle(); });
          return {
            nextFrame: () => frames.length ? Promise.resolve({ ok: true, line: frames.shift() }) : new Promise((r) => waiters.push(r)),
            close: () => socket.destroy(),
          };
        },
        runChild: async () => 0,
      });
      expect(code).toBe(0);
      expect(attempts).toBe(2);
      expect(errLines).toEqual([]);
    } finally {
      await fixture.close();
    }
  });

  it("prints the offline notice once across nested turns even when a stale profile exists on disk", async () => {
    const staleBackend = {
      profile: {
        id: "local",
        default: true,
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: join(tempDir(), "gone.sock") } },
        auth: { kind: "peer" },
        trust: { kind: "local_peer" },
        expected: {
          backendId: "dure-local",
          generation: "local-v1-22222222222222222222222222222222",
          protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
          capabilities: ["backend.connection.persistent", HEAVY_TURN_CAPABILITY],
        },
        deadlineMs: 5_000,
      },
      transportOptions: {},
    };
    const notices = [];
    const code = await runTurnCommand(["--", "outer"], {
      environment: {},
      loadBackend: async () => staleBackend,
      pause: async () => {},
      stderr: (t) => notices.push(t),
      runChild: async (_cmd, opts) => runTurnCommand(["--", "inner"], {
        environment: opts.environment,
        loadBackend: async () => staleBackend,
        pause: async () => {},
        stderr: (t) => notices.push(t),
        runChild: async () => 0,
      }),
    });
    expect(code).toBe(0);
    expect(notices).toEqual(["Dure isn't running, so this runs now.\n"]);
  });

  it("does not double-forward SIGINT when any stdio stream is a TTY, and forwards when none is", async () => {
    const killed = [];
    const runWithStreams = async (streams) => {
      const fakeSignals = new EventEmitter();
      const fakeChild = Object.assign(new EventEmitter(), {
        exitCode: null,
        signalCode: null,
        kill(sig) { killed.push(sig); },
      });
      const promise = runTurnChild(["cmd"], {
        platform: "darwin",
        streams,
        signals: fakeSignals,
        spawnProcess: () => fakeChild,
      });
      fakeSignals.emit("SIGINT", "SIGINT");
      fakeChild.emit("close", 0, null);
      await promise;
    };
    // Redirected stdin with TTY stdout: kernel sends SIGINT to the process group, so do not double-send.
    await runWithStreams([{ isTTY: false }, { isTTY: true }, { isTTY: true }]);
    expect(killed).toEqual([]);
    // Non-TTY everywhere (agent tool shell / cron): forward SIGINT explicitly.
    await runWithStreams([{ isTTY: false }, { isTTY: false }, { isTTY: false }]);
    expect(killed).toEqual(["SIGINT"]);
  });

  it("aborts immediately on SIGINT during a backend_busy admission retry pause", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      const fakeSignals = new EventEmitter();
      let attempts = 0;
      let pauseStarted;
      const pauseReached = new Promise((resolve) => { pauseStarted = resolve; });
      const runPromise = runTurnCommand(["--", "retry-cancel"], {
        loadBackend: async () => fixture.backend,
        signals: fakeSignals,
        pause: () => {
          pauseStarted();
          return new Promise(() => {}); // would block forever if not abort-aware
        },
        openStream: (profile, input) => {
          attempts += 1;
          const req = JSON.parse(input.toString("utf8"));
          const busyFrame = Buffer.from(JSON.stringify({
            schemaVersion: 1,
            apiVersion: "dure.backend-transport/v1",
            kind: "dure.backend.error",
            requestId: req.requestId,
            backend: {
              id: profile.expected.backendId,
              generation: profile.expected.generation,
              protocol: { major: 1, minor: 0 },
              capabilities: profile.expected.capabilities,
              observedAtMs: Date.now(),
            },
            error: {
              code: "backend_busy",
              message: "backend request capacity is exhausted",
              details: { disposition: "retry_same" },
            },
          }));
          let sent = false;
          return {
            async nextFrame() {
              if (!sent) { sent = true; return { ok: true, line: busyFrame }; }
              return { ok: false, reason: "closed" };
            },
            close() {},
          };
        },
        runChild: async () => 0,
      });
      await pauseReached;
      fakeSignals.emit("SIGINT", "SIGINT");
      const code = await runPromise;
      expect(code).toBe(130);
      expect(attempts).toBe(1);
    } finally {
      await fixture.close();
    }
  });

  it("re-queues waiting commands on the replacement backend after a backend update so they still run one after another", async () => {
    const firstBackend = await startFixtureTurnServer({
      limit: 1,
      generation: "local-v1-11111111111111111111111111111111",
    });
    let replacementBackend = null;
    let currentBackend = firstBackend.backend;
    try {
      let releaseHolder;
      const holderDone = new Promise((resolve) => { releaseHolder = resolve; });
      let holderReadyResolve;
      const holderReady = new Promise((resolve) => { holderReadyResolve = resolve; });

      const holderPromise = runTurnCommand(["--", "initial-holder"], {
        loadBackend: async () => currentBackend,
        runChild: async () => {
          holderReadyResolve();
          await holderDone;
          return 0;
        },
      });
      await holderReady;

      let activeWaiters = 0;
      let maxActiveWaiters = 0;
      const ran = [];
      const err1 = [];
      const err2 = [];
      const pause = () => new Promise((resolve) => setTimeout(resolve, 25));

      const makeWaiter = (name, errs) => runTurnCommand(["--", name], {
        loadBackend: async () => currentBackend,
        pause,
        stderr: (t) => errs.push(t),
        runChild: async () => {
          activeWaiters += 1;
          maxActiveWaiters = Math.max(maxActiveWaiters, activeWaiters);
          ran.push(`${name}:start`);
          await new Promise((resolve) => setTimeout(resolve, 60));
          ran.push(`${name}:end`);
          activeWaiters -= 1;
          return 0;
        },
      });

      const waiter1 = makeWaiter("waiter-1", err1);
      const waiter2 = makeWaiter("waiter-2", err2);

      const waitBothQueued = Date.now() + 3_000;
      while (firstBackend.waiting.length < 2 && Date.now() < waitBothQueued) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      expect(firstBackend.waiting).toHaveLength(2);
      expect(maxActiveWaiters).toBe(0);

      // Replace the backend: old backend drops its connections and stops; a new
      // generation comes up shortly afterwards while the two waiters reconnect.
      await firstBackend.close();
      await new Promise((resolve) => setTimeout(resolve, 40));
      replacementBackend = await startFixtureTurnServer({
        limit: 1,
        generation: "local-v1-22222222222222222222222222222222",
      });
      currentBackend = replacementBackend.backend;

      expect(await waiter1).toBe(0);
      expect(await waiter2).toBe(0);
      releaseHolder();
      expect(await holderPromise).toBe(0);

      // The two waiting commands ran strictly one after the other on the new backend.
      expect(maxActiveWaiters).toBe(1);
      expect(ran).toHaveLength(4);
      expect(ran[0].endsWith(":start")).toBe(true);
      expect(ran[1].endsWith(":end")).toBe(true);
      expect(ran[2].endsWith(":start")).toBe(true);
      expect(ran[3].endsWith(":end")).toBe(true);

      // Neither printed the offline notice, and each printed at most one wait line.
      expect(err1.join("")).not.toContain("Dure isn't running");
      expect(err2.join("")).not.toContain("Dure isn't running");
      expect(err1.join("").trim().split("\n")).toHaveLength(1);
      expect(err2.join("").trim().split("\n")).toHaveLength(1);
    } finally {
      await firstBackend.close();
      if (replacementBackend) await replacementBackend.close();
    }
  });

  it("gets in line on the new backend when a command asks during a backend update, and falls back only if none returns", async () => {
    const deadProfile = {
      profile: {
        id: "local",
        default: true,
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: join(tempDir(), "old.sock") } },
        auth: { kind: "peer" },
        trust: { kind: "local_peer" },
        expected: {
          backendId: "dure-local",
          generation: "local-v1-11111111111111111111111111111111",
          protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
          capabilities: ["backend.connection.persistent", HEAVY_TURN_CAPABILITY],
        },
        deadlineMs: 5_000,
      },
      transportOptions: {},
    };
    const replacement = await startFixtureTurnServer({
      limit: 1,
      generation: "local-v1-33333333333333333333333333333333",
    });
    try {
      // Hold the single turn on the replacement backend so the switching newcomer must wait.
      let releaseHolder;
      const holderDone = new Promise((resolve) => { releaseHolder = resolve; });
      let holderReadyResolve;
      const holderReady = new Promise((resolve) => { holderReadyResolve = resolve; });
      const holderPromise = runTurnCommand(["--", "new-holder"], {
        loadBackend: async () => replacement.backend,
        runChild: async () => {
          holderReadyResolve();
          await holderDone;
          return 0;
        },
      });
      await holderReady;

      let reads = 0;
      const err = [];
      let newcomerRan = false;
      const newcomer = runTurnCommand(["--", "during-switch"], {
        loadBackend: async () => {
          reads += 1;
          return reads <= 2 ? deadProfile : replacement.backend;
        },
        pause: () => new Promise((resolve) => setTimeout(resolve, 20)),
        stderr: (t) => err.push(t),
        runChild: async () => {
          newcomerRan = true;
          return 0;
        },
      });

      const waitQueued = Date.now() + 3_000;
      while (replacement.waiting.length === 0 && Date.now() < waitQueued) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      expect(replacement.waiting).toHaveLength(1);
      expect(newcomerRan).toBe(false);

      releaseHolder();
      expect(await holderPromise).toBe(0);
      expect(await newcomer).toBe(0);
      expect(newcomerRan).toBe(true);
      expect(err.join("")).not.toContain("Dure isn't running");
      expect(err.join("")).toMatch(/^Waits for 1 other heavy command/u);

      // When a waiting command's backend truly stops and never returns, it falls back once.
      const stopping = await startFixtureTurnServer({
        limit: 1,
        generation: "local-v1-44444444444444444444444444444444",
      });
      let stopHolderRelease;
      const stopHolderDone = new Promise((resolve) => { stopHolderRelease = resolve; });
      let stopHolderReadyResolve;
      const stopHolderReady = new Promise((resolve) => { stopHolderReadyResolve = resolve; });
      const stopHolder = runTurnCommand(["--", "stopping-holder"], {
        loadBackend: async () => stopping.backend,
        runChild: async () => {
          stopHolderReadyResolve();
          await stopHolderDone;
          return 0;
        },
      });
      await stopHolderReady;

      const fallbackErr = [];
      let fallbackRan = false;
      const waitingFallback = runTurnCommand(["--", "after-permanent-stop"], {
        loadBackend: async () => stopping.backend,
        pause: async () => {},
        stderr: (t) => fallbackErr.push(t),
        runChild: async () => {
          fallbackRan = true;
          return 0;
        },
      });
      const waitStoppedQueued = Date.now() + 3_000;
      while (stopping.waiting.length === 0 && Date.now() < waitStoppedQueued) {
        await new Promise((resolve) => setTimeout(resolve, 15));
      }
      await stopping.close();
      expect(await waitingFallback).toBe(0);
      expect(fallbackRan).toBe(true);
      expect(fallbackErr.join("")).toContain("Dure isn't running, so this runs now.");
      stopHolderRelease();
      expect(await stopHolder).toBe(0);
    } finally {
      await replacement.close();
    }
  });

  it("bounds the wire command label for oversized commands and fails open if request construction throws", async () => {
    const fixture = await startFixtureTurnServer({ limit: 1 });
    try {
      const hugeArg = "x".repeat(100_000);
      let ran = false;
      const err = [];
      expect(await runTurnCommand(["--", "node", "-e", hugeArg], {
        loadBackend: async () => fixture.backend,
        stderr: (t) => err.push(t),
        runChild: async (cmd) => {
          expect(cmd[2]).toBe(hugeArg);
          ran = true;
          return 0;
        },
      })).toBe(0);
      expect(ran).toBe(true);
      expect(err).toEqual([]);

      // An invalid/corrupted profile that fails request validation still fails open cleanly.
      const invalidBackend = {
        profile: {
          ...fixture.backend.profile,
          expected: { ...fixture.backend.profile.expected, generation: "not-a-valid-generation" },
        },
        transportOptions: {},
      };
      const fallbackErr = [];
      expect(await runTurnCommand(["--", "fallback-cmd"], {
        loadBackend: async () => invalidBackend,
        stderr: (t) => fallbackErr.push(t),
        runChild: async () => 0,
      })).toBe(0);
      expect(fallbackErr).toEqual(["Dure isn't running, so this runs now.\n"]);
    } finally {
      await fixture.close();
    }
  });
});
