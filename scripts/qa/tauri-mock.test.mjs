import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import { describe, expect, test } from "vitest";

const mockSource = readFileSync(
  new URL("./tauri-mock.js", import.meta.url),
  "utf8",
);
const perfSource = readFileSync(
  new URL("./frontend-perf.mjs", import.meta.url),
  "utf8",
);

function loadMock({ window = {}, ...page } = {}) {
  const sandbox = {
    atob,
    window,
    ...page,
  };
  runInNewContext(mockSource, sandbox);
  return sandbox.window.__TAURI_INTERNALS__;
}

describe("frontend performance Tauri mock contracts", () => {
  test("boots with no interrupted spawn receipts", async () => {
    const tauri = loadMock();

    await expect(tauri.invoke("spawn_receipts_list_running")).resolves.toEqual([]);
  });

  test("says its window is in front while the page has focus", async () => {
    for (const focused of [true, false]) {
      const tauri = loadMock({ document: { hasFocus: () => focused } });

      await expect(tauri.invoke("plugin:window|is_focused")).resolves.toBe(focused);
    }
  });

  test("opens the performance terminal through the canonical Hmux surface", async () => {
    const tauri = loadMock();

    await expect(tauri.invoke("app_caps")).resolves.toMatchObject({
      features: expect.arrayContaining(["hmux.standalone-terminal-surface-v1"]),
    });
    const session = await tauri.invoke("hmux_standalone_create", { request: {} });
    const receipt = await tauri.invoke("hmux_structured_terminal_attach", {
      observerId: "perf-observer",
      sessionId: session.sessionId,
      workspaceId: session.workspaceId,
    });

    expect(receipt).toMatchObject({
      terminalEpoch: session.terminalEpoch,
      initialDeliveryRecordCount: 1,
      session,
    });
    await expect(
      tauri.invoke("hmux_structured_terminal_next", {
        observerId: "perf-observer",
      }),
    ).resolves.toHaveProperty("byteLength", 126);
    const resizeReceipt = tauri.invoke("hmux_structured_terminal_next", {
      observerId: "perf-observer",
    });
    await expect(
      tauri.invoke("hmux_structured_terminal_upstream", {
        observerId: "perf-observer",
        record: [],
      }),
    ).resolves.toBe("1");
    await expect(resizeReceipt).resolves.toHaveProperty("byteLength", 52);
    await expect(
      tauri.invoke("hmux_structured_terminal_next", {
        observerId: "perf-observer",
      }),
    ).resolves.toHaveProperty("byteLength", 631);
    expect(perfSource).toContain('dock.openTerminalPanel(id, { kind: "local" })');
    expect(perfSource).not.toContain("openLegacyLocalTerminalOn");
  });
});

describe("Tauri stand-in in a plain browser", () => {
  test("answers as the frontend build of the page that loaded it", async () => {
    const tauri = loadMock({
      document: { currentScript: { dataset: { buildId: "0.2.124+abc" } } },
    });

    await expect(tauri.invoke("app_caps")).resolves.toMatchObject({ buildId: "0.2.124+abc" });
  });

  test("keeps its own build when injected by a harness", async () => {
    await expect(loadMock().invoke("app_caps")).resolves.toMatchObject({
      buildId: "perf-mock-build",
    });
  });

  test("leaves the bridge of a real Tauri window alone", () => {
    const bridge = { invoke: () => Promise.resolve("native") };

    expect(loadMock({ window: { __TAURI_INTERNALS__: bridge } })).toBe(bridge);
  });
});
