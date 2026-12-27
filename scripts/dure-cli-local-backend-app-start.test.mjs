import { spawn } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  APP_IS_OPEN_ENVIRONMENT,
  APP_PROCESS_ENVIRONMENT,
  appThatStartedItIsGone,
  noteAppStart,
} from "../cli/lib/local-backend-app-start.mjs";
import { localBackendServiceEnvironment } from "../cli/lib/local-backend-environment.mjs";

const descriptor = { processId: 4060, generation: `local-v1-${"a".repeat(32)}` };
const started = { processId: descriptor.processId };
const environmentOf = (pid) => ({ [APP_PROCESS_ENVIRONMENT]: String(pid) });
const thisApp = { ...environmentOf(process.pid), [APP_IS_OPEN_ENVIRONMENT]: "1" };

let root;
let earlierApp;
beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "dure-app-start-"));
  earlierApp = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
});
afterEach(() => {
  earlierApp.kill("SIGKILL");
  rmSync(root, { recursive: true, force: true });
});

const quit = (app) =>
  new Promise((resolve) => {
    app.once("exit", resolve);
    app.kill("SIGKILL");
  });
const isGone = (environment = thisApp, of = descriptor, platform = "darwin") =>
  appThatStartedItIsGone(root, of, environment, platform);

describe.skipIf(process.platform === "win32")("the app process that started the local backend", () => {
  it("is gone once that app quit, and not before", async () => {
    noteAppStart(root, started, descriptor, environmentOf(earlierApp.pid), "darwin");
    expect(isGone()).toBe(false);
    await quit(earlierApp);
    expect(isGone()).toBe(true);
  });

  it("is gone when another process has its ID now", () => {
    noteAppStart(root, started, descriptor, environmentOf(earlierApp.pid), "darwin");
    const path = join(root, "cache", "local-backend", "started-by-app.json");
    const note = JSON.parse(readFileSync(path, "utf8"));
    note.app.startedAt = "Thu Jan  1 00:00:00 2026";
    writeFileSync(path, JSON.stringify(note), { mode: 0o600 });
    expect(isGone()).toBe(true);
  });

  it("is not asked about a backend that no app started, or that a later start replaced", async () => {
    expect(isGone()).toBe(false);
    noteAppStart(root, started, descriptor, {}, "darwin");
    expect(isGone()).toBe(false);
    noteAppStart(root, started, descriptor, environmentOf(earlierApp.pid), "darwin");
    await quit(earlierApp);
    expect(isGone(thisApp, { ...descriptor, processId: 4061 })).toBe(false);
    expect(isGone(thisApp, { ...descriptor, generation: `local-v1-${"b".repeat(32)}` })).toBe(false);
  });

  it("is not noted for a backend that another program started", async () => {
    noteAppStart(root, { processId: 4061 }, descriptor, environmentOf(earlierApp.pid), "darwin");
    await quit(earlierApp);
    expect(isGone()).toBe(false);
  });

  it("matters only to an open app on a Mac", async () => {
    noteAppStart(root, started, descriptor, environmentOf(earlierApp.pid), "darwin");
    await quit(earlierApp);
    expect(isGone({})).toBe(false);
    // An app that still opens does not wait for a new backend.
    expect(isGone(environmentOf(process.pid))).toBe(false);
    expect(isGone(thisApp, descriptor, "linux")).toBe(false);
  });

  it("does not reach the backend's own environment", () => {
    const environment = localBackendServiceEnvironment({ ...process.env, ...thisApp });
    expect(environment[APP_PROCESS_ENVIRONMENT]).toBeUndefined();
    expect(environment[APP_IS_OPEN_ENVIRONMENT]).toBeUndefined();
  });
});
