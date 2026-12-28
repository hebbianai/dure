import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "./i18n";
import type { HubProbe, HubProbeSession } from "./ipc";
import type { SessionAccountOutcome } from "./sessionAccountWire";
import type { ServerReport } from "./census";

const native = vi.hoisted(() => ({
  hubList: vi.fn(),
  hubLayouts: vi.fn(),
  listServers: vi.fn(),
  takeSessionCensus: vi.fn(),
  hubOpen: vi.fn(),
  attachHubSession: vi.fn(),
  hubSessionAccounts: vi.fn(),
}));
vi.mock("./ipc", () => ({ ipc: native }));
vi.mock("@tauri-apps/plugin-biometric", () => ({
  checkStatus: () => Promise.resolve({ isAvailable: false }),
  authenticate: () => Promise.reject(new Error("unavailable")),
}));

import { startApp } from "./app";
import { HOLD_DELAY_MS } from "./pressHold";

const hub = { id: "qa-hub", box_label: "QA computer", endpoint: "qa", relay_offered: true };
function session(id: string, boxId = "local"): HubProbeSession {
  return {
    session_id: id, session_name: id, workspace_id: "qa-project", session_class: "standalone",
    lifecycle: "ready", provider_id: "codex", runner_principal: "qa", runner_instance: "qa",
    channel_epoch: "1", host_instance_id: id, terminal_epoch: "1", capabilities: [], ready: true,
    box_id: boxId, box_label: boxId, launch_program: null,
  };
}
function probe(sessions: HubProbeSession[]): HubProbe {
  return {
    ...hub, device_label: "QA phone", sessions, layout_note: null, direct_pairing: null,
    direct_pairing_error: null, unreachable: [],
    layout: {
      desktop_order: ["QA"],
      placements: Object.fromEntries(sessions.map((row, order) => [row.session_id,
        { desktop: "QA", project: "QA project", order }])),
    },
  };
}
async function settle(): Promise<void> {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
}
let root: HTMLElement;
let dispose: (() => void) | undefined;
function hidden(value: boolean): void {
  Object.defineProperty(document, "visibilityState", {
    configurable: true, value: value ? "hidden" : "visible",
  });
  document.dispatchEvent(new Event("visibilitychange"));
}
async function launch(): Promise<void> {
  dispose = startApp(root);
  await settle();
}
function button(selector: string): HTMLButtonElement {
  const result = root.querySelector<HTMLButtonElement>(selector);
  if (!result) throw new Error(`Missing ${selector}: ${root.textContent}`);
  return result;
}
function holdHub(): (sessions?: HubProbeSession[]) => void {
  let release!: (value: HubProbe) => void;
  native.hubOpen.mockImplementationOnce(() => new Promise<HubProbe>((resolve) => { release = resolve; }));
  return (sessions = [session("existing"), session("desktop-created")]) => release(probe(sessions));
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  localStorage.clear();
  Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
  native.hubList.mockResolvedValue([hub]);
  native.hubLayouts.mockResolvedValue({});
  native.listServers.mockResolvedValue({ version: 3, servers: [] });
  native.takeSessionCensus.mockResolvedValue([]);
  native.hubOpen.mockResolvedValue(probe([session("existing")]));
  root = document.createElement("div");
  document.body.replaceChildren(root);
});
afterEach(() => {
  // Let go of the terminal fields' caret polls, as app.test.ts does.
  (document.activeElement as HTMLElement | null)?.blur();
  dispose?.();
  dispose = undefined;
  document.dispatchEvent(new Event("selectionchange"));
  root.remove();
  vi.useRealTimers();
});

it("ends the refresh when the Hub answers while direct SSH is pending, and keeps the direct census single-flight", async () => {
  const ssh = deferred<ServerReport[]>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  await launch();

  expect(button('[data-session-id="existing"]').disabled).toBe(false);
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);

  const release = holdHub();
  button(".home__refresh").click();
  await settle();
  expect(root.querySelector(".home__pull--busy")).not.toBeNull();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
  release();
  await settle();
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  expect(button('[data-session-id="desktop-created"]').disabled).toBe(false);

  ssh.resolve([]);
  await settle();
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  expect(button('[data-session-id="existing"]').disabled).toBe(false);
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
});

it.each(["startup", "automatic"])("publishes each Hub independently during %s, including empty and unreachable results", async (mode) => {
  const slowHub = { ...hub, id: "slow-hub" };
  native.hubList.mockResolvedValue([hub, slowHub]);
  native.hubOpen.mockImplementation(async (id) => probe([session(id)]));
  if (mode === "automatic") await launch();
  const slow = deferred<HubProbe>();
  native.hubOpen.mockImplementation((id) => id === slowHub.id
    ? slow.promise : Promise.resolve(probe([session("fast-result")])));
  if (mode === "startup") await launch();
  else await vi.advanceTimersByTimeAsync(2_000);

  expect(button('[data-session-id="fast-result"]').disabled).toBe(false);
  if (mode === "automatic") expect(button('[data-session-id="slow-hub"]').disabled).toBe(false);
  await vi.advanceTimersByTimeAsync(10_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(mode === "startup" ? 2 : 4);
  slow.resolve(probe([session("slow-result")]));
  await settle();
  expect(button('[data-session-id="fast-result"]').disabled).toBe(false);
  expect(button('[data-session-id="slow-result"]').disabled).toBe(false);
  expect(root.querySelector(".home__pull--busy")).toBeNull();

  const slowAgain = deferred<HubProbe>();
  native.hubOpen.mockImplementation((id) => id === slowHub.id
    ? slowAgain.promise : Promise.resolve(probe([])));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(root.querySelector('[data-session-id="fast-result"]')).toBeNull();
  expect(button('[data-session-id="slow-result"]').disabled).toBe(false);
  slowAgain.reject(new Error("offline"));
  await settle();
  expect(button('[data-session-id="slow-result"]').disabled).toBe(true);
});

// Work shows as the shared status mark's green breathing badge on the row.
const WORKING_MARK = '.session-row__badge[data-agent-motion="breathe"]';

it("reflects working and waiting transitions within two seconds on visible Home", async () => {
  const entry = session("existing");
  native.hubOpen.mockResolvedValue(probe([{ ...entry, presentation: { displayState: "waiting" } }]));
  await launch();
  const row = () => button('[data-session-id="existing"]');
  expect(row().querySelector(WORKING_MARK)).toBeNull();
  native.hubOpen.mockResolvedValue(probe([{ ...entry, presentation: { displayState: "working" } }]));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(row().querySelector(WORKING_MARK)).not.toBeNull();
  native.hubOpen.mockResolvedValue(probe([{ ...entry, presentation: { displayState: "waiting" } }]));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(row().querySelector(WORKING_MARK)).toBeNull();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
});

it.each(["local", "ssh-tail"])("shows a desktop-created %s agent on visible Home without a gesture", async (box) => {
  await launch();
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(1);
  native.hubOpen.mockResolvedValue(probe([session("existing"), session("desktop-created", box)]));

  await vi.advanceTimersByTimeAsync(2_000);

  expect(root.querySelectorAll(".work-row__open")).toHaveLength(2);
  expect(root.textContent).toContain("desktop-created");
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
  expect(root.querySelector(".home__pull--busy")).toBeNull();
});

it.each([".work-row__open", ".work-fold"])("guards %s against native selection while allowing scrolling", (selector) => {
  // Read the source because jsdom aliases user-select and drops the iOS callout property.
  const workStyles = readFileSync(join(import.meta.dirname, "workList.css"), "utf8");
  const rules = workStyles.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g);
  const declarations = [...rules]
    .filter(([, selectors]) => selectors.split(",").some((part) => part.trim() === selector))
    .flatMap(([,, body]) => body.split(";").map((part) => part.trim()));
  expect(declarations).toEqual(expect.arrayContaining([
    "touch-action: pan-y", "user-select: none", "-webkit-user-select: none", "-webkit-touch-callout: none",
  ]));
});

it.each(["hold", "pointerup", "pointercancel", "removed"])("keeps a Work row through a refresh until %s", async (end) => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  const row = button(".work-row__open");
  const pointer = { pointerType: "touch", pointerId: 1, bubbles: true };
  row.dispatchEvent(new PointerEvent("pointerdown", pointer));
  await vi.advanceTimersByTimeAsync(300);
  release(end === "removed" ? [session("desktop-created")] : undefined);
  await settle();
  expect(row.isConnected).toBe(true);
  expect(root.textContent).not.toContain("desktop-created");
  if (end === "removed") {
    row.dispatchEvent(new PointerEvent("pointerup", pointer));
    row.click();
    expect(native.attachHubSession).not.toHaveBeenCalled();
  } else if (end !== "hold") row.dispatchEvent(new PointerEvent(end, pointer));
  await vi.advanceTimersByTimeAsync(HOLD_DELAY_MS - 300);
  expect(root.querySelectorAll(".row-menu")).toHaveLength(end === "hold" ? 1 : 0);
  if (end === "hold") expect(root.querySelector("#row-menu-title")?.textContent).toContain("existing");
  expect(root.textContent).toContain("desktop-created");
});

it("never transfers a hold to a different Host with the same session id", async () => {
  const host = { ...hub, id: "other", account: { user: "qa", host_key_fingerprints: ["SHA256:qa"] } };
  native.hubList.mockResolvedValue([hub, host]);
  native.hubOpen.mockImplementation(async (id) => probe(id === hub.id ? [session("existing")] : []));
  await launch();
  await vi.advanceTimersByTimeAsync(1_700);
  const row = button(".work-row__open");
  row.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1 }));
  const other = { ...session("existing", "this-laptop"), session_name: "other session" };
  native.hubOpen.mockImplementation(async (id) => probe(id === host.id ? [other] : []));
  await vi.advanceTimersByTimeAsync(300);
  expect(row.isConnected).toBe(true);
  await vi.advanceTimersByTimeAsync(HOLD_DELAY_MS - 300);
  expect(root.querySelector(".row-menu")).toBeNull();
  expect(button(".work-row__open").textContent).toContain("other session");
});

it.each(["answer", "error"])("ignores a late account %s after opening another Host's same-id row", async (late) => {
  const hosts = ["alpha", "beta"].map((id) => ({
    ...hub, id, box_label: id, account: { user: id, host_key_fingerprints: [`SHA256:${id}`] },
  }));
  native.hubList.mockResolvedValue(hosts);
  native.hubOpen.mockImplementation(async (id) => probe([{
    ...session("shared", "this-laptop"), session_name: id, presentation: { account: { label: id } },
  }]));
  const first = deferred<SessionAccountOutcome>();
  native.hubSessionAccounts.mockImplementation(async (id) => id === "alpha" ? first.promise : {
    outcome: "listed", code: null, detail: null, accounts: [{ account_id: "beta", label: "Beta login", current: true, pending: false }],
  });
  await launch();
  const open = async (id: string) => {
    const row = [...root.querySelectorAll(".work-row__open")].find((node) => node.textContent?.includes(id));
    row!.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1 }));
    await vi.advanceTimersByTimeAsync(HOLD_DELAY_MS);
    [...root.querySelectorAll<HTMLButtonElement>(".row-menu__item")]
      .find((item) => item.textContent === t("account.action"))!.click();
    await settle();
    expect(native.hubSessionAccounts).toHaveBeenLastCalledWith(id, "shared");
  };
  await open("alpha");
  button(".account-sheet .pair-button--ghost").click();
  await open("beta");
  const sheet = root.querySelector(".account-sheet");
  expect(sheet?.textContent).toContain("Beta login");
  if (late === "answer") first.resolve({ outcome: "listed", code: null, detail: null, accounts: [] });
  else first.reject(new Error("late error"));
  await settle();
  expect(root.querySelector(".account-sheet")).toBe(sheet);
});

it("finishes a manual Search refresh when a press turns into a scroll", async () => {
  await launch();
  button(".work-search").click();
  const release = holdHub();
  button(".home__refresh").click();
  await settle();
  const row = button(".work-results .work-row__open");
  row.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1 }));
  release();
  await settle();
  expect(row.isConnected).toBe(true);
  row.dispatchEvent(new PointerEvent("pointercancel", { pointerId: 1 }));
  await vi.advanceTimersByTimeAsync(0);
  expect(button(".home__refresh").disabled).toBe(false);
  expect(root.querySelector(".work-results")?.textContent).toContain("desktop-created");
  expect(root.querySelector(".row-menu")).toBeNull();
});

it.each(["list", "Search field"])("keeps the %s as it is for a listing that lands during a swipe, taken back", async (part) => {
  localStorage.setItem("dure.work.lastConversation", JSON.stringify({ hubId: hub.id, sessionId: "existing" }));
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  // Search asks for no listing; one asked before it opened still lands.
  if (part !== "list") button(".work-search").click();
  const kept = root.querySelector<HTMLElement>(part === "list" ? ".work-row__open" : ".workspace__list input")!;
  kept.focus();
  const touch = (type: string, clientX: number, timeStamp: number) => {
    const event = new Event(type, { bubbles: true, cancelable: true });
    Object.defineProperties(event, { touches: { value: [{ clientX, clientY: 100 }] }, timeStamp: { value: timeStamp } });
    root.querySelector(".work-row__open")!.dispatchEvent(event);
  };
  touch("touchstart", 300, 0);
  touch("touchmove", 240, 200);
  expect(root.querySelector(".workspace--sliding")).not.toBeNull();
  release();
  await settle();
  expect(kept.isConnected).toBe(true);
  expect(root.textContent).not.toContain("desktop-created");
  touch("touchcancel", 240, 300);
  await settle();
  expect(root.querySelector(".workspace--sliding")).toBeNull();
  if (part === "list") expect(root.textContent).toContain("desktop-created");
  else expect(document.activeElement).toBe(kept);
});

it("keeps unchanged Home nodes and focus, and preserves row identity when another row is inserted", async () => {
  await launch();
  const row = button(".work-row__open");
  row.focus();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(button(".work-row__open")).toBe(row);
  expect(document.activeElement).toBe(row);
  root.querySelector<HTMLElement>(".home__body")!.scrollTop = 240;
  native.hubOpen.mockResolvedValue(probe([session("inserted-first"), session("existing")]));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(document.activeElement?.textContent).toContain("existing");
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(2);
  expect(root.querySelector(".home__body")?.scrollTop).toBe(240);
});

it("pauses while hidden, caches an in-flight result without redrawing, and reads again at once on return", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  const row = button(".work-row__open");
  hidden(true);
  release();
  await settle();
  expect(button(".work-row__open")).toBe(row);
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  hidden(false);
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(2);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  await settle();
  await vi.advanceTimersByTimeAsync(1_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
});

it("keeps the two-second rhythm after a moment away", async () => {
  await launch();
  hidden(true);
  await vi.advanceTimersByTimeAsync(1_000);
  hidden(false);
  expect(native.hubOpen).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
});

it("does not refresh settings or replace its focused control when an earlier Home request completes", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  button(".work-foot__settings").click();
  await settle();
  await vi.advanceTimersByTimeAsync(0);
  const settings = root.querySelector(".settings");
  const focused = button("button");
  focused.focus();
  release();
  await settle();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(root.querySelector(".settings")).toBe(settings);
  expect(document.activeElement).toBe(focused);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
});

it("preserves a typed SSH form, its caret and focus across an earlier automatic response", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  button(".work-foot__computers").click();
  button(".computers-sheet__row:nth-child(2)").click();
  const input = root.querySelector<HTMLInputElement>(".ssh-add__input");
  expect(input).not.toBeNull();
  if (!input) return;
  input.value = "typed-host.example";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.focus();
  input.setSelectionRange(3, 8);
  release();
  await settle();
  await vi.advanceTimersByTimeAsync(60_000);
  hidden(true);
  hidden(false);
  expect(root.querySelector(".ssh-add__input")).toBe(input);
  expect(input.value).toBe("typed-host.example");
  expect([input.selectionStart, input.selectionEnd]).toEqual([3, 8]);
  expect(document.activeElement).toBe(input);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
});

it("clears a queued full refresh in state without replacing the form the person navigated to", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  button(".home__refresh").click();
  button(".work-foot__computers").click();
  button(".computers-sheet__row:nth-child(2)").click();
  const input = root.querySelector<HTMLInputElement>(".ssh-add__input");
  expect(input).not.toBeNull();
  if (!input) return;
  input.value = "draft.example";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.focus();
  release();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  expect(root.querySelector(".ssh-add__input")).toBe(input);
  expect(document.activeElement).toBe(input);
  button(".ssh-add__bar button").click();
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  expect(button(".home__refresh").disabled).toBe(false);
});

it("does not refresh while the computers sheet covers Home", async () => {
  await launch();
  button(".work-foot__computers").click();
  const sheet = root.querySelector(".sheet--computers");
  expect(sheet).not.toBeNull();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(root.querySelector(".sheet--computers")).toBe(sheet);
  expect(native.hubOpen).toHaveBeenCalledTimes(1);
});

it("keeps polling disabled offline rows and re-enables them after recovery", async () => {
  await launch();
  native.hubOpen.mockRejectedValue(new Error("offline"));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(button(".work-row__open").disabled).toBe(true);
  button(".work-row__open").click();
  expect(root.querySelector(".toast")).toBeNull();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  native.hubOpen.mockResolvedValue(probe([session("existing")]));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(button(".work-row__open").disabled).toBe(false);
});

it("stops startup after teardown instead of launching a census for a retired app", async () => {
  let release!: (rows: typeof hub[]) => void;
  native.hubList.mockImplementationOnce(() => new Promise((resolve) => { release = resolve; }));
  dispose = startApp(root);
  dispose();
  release([hub]);
  await settle();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.listServers).not.toHaveBeenCalled();
  expect(native.hubOpen).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});

it("starts the direct census at once and joins the Hub read a poll began under a second ago", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  button(".home__refresh").click();
  expect(root.querySelector(".home__pull--busy")).not.toBeNull();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(45_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  release();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  expect(button('[data-session-id="desktop-created"]').disabled).toBe(false);
  await vi.advanceTimersByTimeAsync(1_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
});

it("asks a Hub again when the poll's ask is older, and keeps the newer answer when the older lands late", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  await vi.advanceTimersByTimeAsync(1_500);
  native.hubOpen.mockResolvedValueOnce(probe([session("existing"), session("newer")]));
  button(".home__refresh").click();
  await settle();
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  expect(button('[data-session-id="newer"]').disabled).toBe(false);

  release([session("existing"), session("older")]);
  await settle();
  expect(root.querySelector('[data-session-id="older"]')).toBeNull();
  expect(button('[data-session-id="newer"]').disabled).toBe(false);
});

it("does not overlap automatic reads with an in-flight manual census", async () => {
  await launch();
  const release = holdHub();
  button(".home__refresh").click();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  release();
  await settle();
  expect(root.querySelector(".home__pull--busy")).toBeNull();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
});

it("suspends for pagehide and reads at once on pageshow after a while away", async () => {
  await launch();
  window.dispatchEvent(new Event("pagehide"));
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(1);
  window.dispatchEvent(new Event("pageshow"));
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
});

it.each(["visible first", "pageshow first"])("reads at once on return when the page was both put away and hidden (%s)", async (order) => {
  await launch();
  window.dispatchEvent(new Event("pagehide"));
  hidden(true);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(1);
  if (order === "visible first") {
    hidden(false);
    window.dispatchEvent(new Event("pageshow"));
  } else {
    window.dispatchEvent(new Event("pageshow"));
    hidden(false);
  }
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
});

it("asks again at once on return while a poll's ask from before is still out", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  hidden(true);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  hidden(false);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  release();
});

it("does not redraw a suspended page from an in-flight reply before pageshow", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  const before = root.innerHTML;
  window.dispatchEvent(new Event("pagehide"));
  release();
  await settle();
  expect(root.innerHTML).toBe(before);
  window.dispatchEvent(new Event("pageshow"));
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(2);
});

it("tears down timers/listeners and ignores in-flight replies after disposal", async () => {
  await launch();
  const release = holdHub();
  await vi.advanceTimersByTimeAsync(2_000);
  const before = root.innerHTML;
  dispose?.();
  release();
  await settle();
  window.dispatchEvent(new Event("pageshow"));
  hidden(false);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(root.innerHTML).toBe(before);
  expect(vi.getTimerCount()).toBe(0);
});

it("retires a replaced root so only the new app polls", async () => {
  await launch();
  const old = root;
  root = document.createElement("div");
  document.body.replaceChildren(root);
  await launch();
  const before = old.innerHTML;
  native.hubOpen.mockResolvedValue(probe([session("existing"), session("desktop-created")]));
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  expect(root.querySelectorAll(".work-row__open")).toHaveLength(2);
  expect(old.innerHTML).toBe(before);
});
