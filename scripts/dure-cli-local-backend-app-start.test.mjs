import { spawn } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  APP_IS_OPEN_ENVIRONMENT,
  APP_PROCESS_ENVIRONMENT,
  appThatStartedItIsGone,
  noteAppStart,
} from "../cli/lib/local-backend-app-start.mjs";
import { localBackendServiceEnvironment } from "../cli/lib/local-backend-environment.mjs";

// The feature is Mac-only. Supply ps's process-start observation on
// Windows, still using real child processes for liveness and cleanup.
vi.mock("../cli/lib/program-launch.mjs", async (load) => {
  const original = await load();
  if (process.platform !== "win32") return original;
  const { processExists } = await import("../cli/lib/process-exists.mjs");
  return {
    ...original,
    spawnSync(program, args, options) {
      if (program !== "/bin/ps") return original.spawnSync(program, args, options);
      const pid = Number(args.at(-1));
      return { stdout: processExists(pid) ? "started-" + pid : "" };
    },
  };
});

const environmentOf = (pid) => ({ [APP_PROCESS_ENVIRONMENT]: String(pid) });
const thisApp = { ...environmentOf(process.pid), [APP_IS_OPEN_ENVIRONMENT]: "1" };

let root;
let processes;
beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "dure-app-start-"));
  processes = [];
});
afterEach(() => {
  for (const child of processes) child.kill("SIGKILL");
  rmSync(root, { recursive: true, force: true });
});

function start() {
  const child = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
  processes.push(child);
  return child;
}
const quit = (child) =>
  new Promise((resolve) => {
    child.once("exit", resolve);
    child.kill("SIGKILL");
  });
const note = (backend, app) => noteAppStart(root, environmentOf(app.pid), { processId: backend.pid }, "darwin");
const isGone = (backend, environment = thisApp, platform = "darwin") =>
  appThatStartedItIsGone(root, backend.pid, environment, platform);
const noteFile = (backend) => join(root, "cache", "backend-app", `${backend.pid}.json`);
function changeNote(backend, change) {
  const noted = JSON.parse(readFileSync(noteFile(backend), "utf8"));
  writeFileSync(noteFile(backend), JSON.stringify({ ...noted, ...change }), { mode: 0o600 });
}

describe("the app process that started the local backend", () => {
  it("is gone once that app quit, and not before", async () => {
    const [backend, app] = [start(), start()];
    note(backend, app);
    expect(isGone(backend)).toBe(false);
    await quit(app);
    expect(isGone(backend)).toBe(true);
  });

  it("is gone when it quit before the backend started", async () => {
    const [backend, app] = [start(), start()];
    await quit(app);
    note(backend, app);
    expect(isGone(backend)).toBe(true);
  });

  it("is gone when another process has its ID now", () => {
    const [backend, app] = [start(), start()];
    note(backend, app);
    changeNote(backend, { appStartedAt: "Thu Jan  1 00:00:00 2026" });
    expect(isGone(backend)).toBe(true);
  });

  it("is not asked about a backend that no app started", async () => {
    const [backend, app] = [start(), start()];
    noteAppStart(root, {}, { processId: backend.pid }, "darwin");
    expect(isGone(backend)).toBe(false);
    // Nor about one that got the process ID of an earlier backend.
    note(backend, app);
    await quit(app);
    changeNote(backend, { backendStartedAt: "Thu Jan  1 00:00:00 2026" });
    expect(isGone(backend)).toBe(false);
  });

  it("matters only to an open app on a Mac", async () => {
    const [backend, app] = [start(), start()];
    note(backend, app);
    await quit(app);
    expect(isGone(backend, {})).toBe(false);
    // An app that still opens does not wait for a new backend.
    expect(isGone(backend, environmentOf(process.pid))).toBe(false);
    expect(isGone(backend, thisApp, "linux")).toBe(false);
  });

  it("is noted for the backends that run, and no longer for those that ended", async () => {
    const [ended, running, latest, app] = [start(), start(), start(), start()];
    note(ended, app);
    note(running, app);
    await quit(ended);
    // Only notes from before the write are looked at.
    await new Promise((resolve) => setTimeout(resolve, 20));
    note(latest, app);
    expect(readdirSync(join(root, "cache", "backend-app")).sort()).toEqual(
      [running, latest].map(({ pid }) => `${pid}.json`).sort(),
    );
  });

  it("does not reach the backend's own environment", () => {
    const environment = localBackendServiceEnvironment({ ...process.env, ...thisApp });
    expect(environment[APP_PROCESS_ENVIRONMENT]).toBeUndefined();
    expect(environment[APP_IS_OPEN_ENVIRONMENT]).toBeUndefined();
  });
});
