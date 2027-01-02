import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ServerReport } from "./census";
import type { HubProbe, HubProbeSession, ServerRow } from "./ipc";
import { createSessionCensus } from "./sessionCensus";
import { QUEUE_CAPABILITY } from "./workQueue";
import { createWorkQueueController } from "./workQueueController";

const native = vi.hoisted(() => ({
  hubOpen: vi.fn(),
  hubList: vi.fn(),
  listServers: vi.fn(),
  takeSessionCensus: vi.fn(),
}));
vi.mock("./ipc", () => ({ ipc: native }));

type Options = Parameters<typeof createSessionCensus>[0];
type State = ReturnType<Options["current"]>;
const hubs = ["fast", "slow"].map((id) => ({
  id, box_label: id, endpoint: "qa", relay_offered: true,
}));
const session: HubProbeSession = {
  session_id: "qa-session", session_name: "QA agent", workspace_id: "qa", session_class: "standalone",
  lifecycle: "ready", provider_id: "codex", runner_principal: "qa", runner_instance: "qa",
  channel_epoch: "1", host_instance_id: "qa", terminal_epoch: "1", capabilities: [], ready: true,
  box_id: "local", box_label: "QA", launch_program: null,
};
const probe: HubProbe = {
  ...hubs[0], device_label: "QA phone", sessions: [session], layout_note: null,
  direct_pairing: null, direct_pairing_error: null, unreachable: [],
  layout: { desktop_order: ["QA"], placements: { [session.session_id]: { desktop: "QA", project: "QA", order: 0 } } },
};
const reports: ServerReport[] = [{
  server_id: "ssh", server_label: "SSH", outcome: { state: "listed", sessions: [session] },
}];
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
async function settle(): Promise<void> {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
}

let root: HTMLElement;
let state: State;
let epoch: number;
let home: boolean;
let incoming: boolean;
let front: boolean;
const hubAnswered = vi.fn();
let census: ReturnType<typeof createSessionCensus>;
let publish: ReturnType<typeof vi.fn<Options["publish"]>>;
let reconcile: ReturnType<typeof vi.fn<Options["reconcile"]>>;
beforeEach(() => {
  vi.useFakeTimers();
  vi.resetAllMocks();
  root = document.createElement("div");
  document.body.replaceChildren(root);
  epoch = 0;
  home = true;
  incoming = false;
  front = true;
  state = { hubs, hubSessions: {}, hubErrors: {}, hubLayouts: {}, serverListings: {}, hostChecks: {}, censusBusy: false };
  publish = vi.fn((patch) => { state = { ...state, ...patch }; if (front && state.banner) census.noticeShown(state.banner); });
  reconcile = vi.fn(async () => {});
  census = createSessionCensus({
    root, current: () => state, epoch: () => epoch, home: () => home, homeInFront: () => front, incoming: () => incoming, hubAnswered,
    detached: () => census.dispose(), publish, reconcile,
  });
  native.hubOpen.mockResolvedValue(probe);
  native.hubList.mockResolvedValue(hubs);
  native.listServers.mockResolvedValue({ servers: [] });
  native.takeSessionCensus.mockResolvedValue(reports);
});
afterEach(() => {
  census.dispose();
  root.remove();
  vi.useRealTimers();
});

it("ends the refresh when every Hub has answered, and merges the direct census whenever it lands", async () => {
  const ssh = deferred<ServerReport[]>();
  const slow = deferred<HubProbe>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  native.hubOpen.mockImplementation((id) => id === "slow" ? slow.promise : Promise.resolve(probe));
  let ended = false;
  void census.refresh().then(() => { ended = true; });
  await settle();
  expect(Object.keys(state.hubSessions)).toEqual(["fast"]);
  expect(state.censusBusy).toBe(true);
  slow.resolve(probe);
  await settle();
  expect(ended).toBe(true);
  expect(state.censusBusy).toBe(false);
  expect(Object.keys(state.hubSessions)).toEqual(["fast", "slow"]);
  expect(state.hubLayouts).toEqual({ fast: probe.layout, slow: probe.layout });
  expect(state.reports).toBeUndefined();

  // A pull while the direct census still asks joins it and reads the Hubs again.
  await census.refresh();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  expect(state.censusBusy).toBe(false);
  ssh.resolve(reports);
  await settle();
  expect(state.reports).toEqual(reports);
  expect(state.hostChecks.ssh.reachable).toBe(true);
  expect(state.serverListings.ssh.sessions).toEqual([session]);
  expect(Object.keys(state.hubSessions)).toEqual(["fast", "slow"]);
  expect(state.censusBusy).toBe(false);
});

it("follows the direct census on a phone without a Hub", async () => {
  state = { ...state, hubs: [] };
  const ssh = deferred<ServerReport[]>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  let ended = false;
  void census.refresh().then(() => { ended = true; });
  await settle();
  expect(state.censusBusy).toBe(true);
  expect(ended).toBe(false);
  ssh.resolve(reports);
  await settle();
  expect(ended).toBe(true);
  expect(state.reports).toEqual(reports);
  expect(state.censusBusy).toBe(false);
  expect(native.hubOpen).not.toHaveBeenCalled();
});

it("reads only the Hubs for a Hub's own flow, joining a read already asking them", async () => {
  const slow = deferred<HubProbe>();
  native.hubOpen.mockImplementation((id) => id === "slow" ? slow.promise : Promise.resolve(probe));
  let read = false;
  void census.hubs().then(() => { read = true; });
  const joined = census.hubs();
  await settle();
  expect(state.censusBusy).toBe(true);
  expect(read).toBe(false);
  slow.resolve(probe);
  await joined;
  expect(read).toBe(true);
  expect(Object.keys(state.hubSessions)).toEqual(["fast", "slow"]);
  expect(state.censusBusy).toBe(false);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(native.takeSessionCensus).not.toHaveBeenCalled();

  state = { ...state, hubs: [] };
  const count = publish.mock.calls.length;
  await census.hubs();
  expect(publish).toHaveBeenCalledTimes(count);
});

it.each(["reset", "dispose", "detach"])("fences every remaining source after %s during a partially published flight", async (action) => {
  const ssh = deferred<ServerReport[]>();
  const slow = deferred<HubProbe>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  native.hubOpen.mockImplementation((id) => id === "slow" ? slow.promise : Promise.resolve(probe));
  const flight = census.refresh();
  await settle();
  expect(state.hubSessions.fast.sessions).toEqual([session]);
  if (action === "reset") epoch += 1;
  else if (action === "dispose") census.dispose();
  else root.remove();
  state = { ...state, hubs: [], hubSessions: {}, hubLayouts: {}, censusBusy: false };
  const count = publish.mock.calls.length;
  slow.reject({ code: "hub_refused" });
  ssh.resolve(reports);
  await flight;
  expect(publish).toHaveBeenCalledTimes(count);
  expect(reconcile).not.toHaveBeenCalled();
  expect(state.hubSessions).toEqual({});
  expect(state.reports).toBeUndefined();
});

it("coalesces a new epoch's refresh behind all old sources without publishing their late results", async () => {
  const ssh = deferred<ServerReport[]>();
  const slow = deferred<HubProbe>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  native.hubOpen.mockImplementationOnce(() => Promise.resolve(probe)).mockReturnValueOnce(slow.promise);
  void census.refresh();
  await settle();
  epoch += 1;
  state = { ...state, hubSessions: {}, hubLayouts: {}, censusBusy: false };
  const count = publish.mock.calls.length;
  void census.refresh();
  const flight = census.refresh();
  slow.resolve({ ...probe, sessions: [{ ...session, session_id: "retired" }] });
  ssh.resolve([]);
  await flight;
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  expect(JSON.stringify(publish.mock.calls.slice(count))).not.toContain("retired");
  expect(state.hubSessions.slow.sessions).toEqual([session]);
  expect(state.censusBusy).toBe(false);
});

it("reconciles a revoked pairing after every Hub so late catalogs cannot restore cleared sessions", async () => {
  const ssh = deferred<ServerReport[]>();
  const slow = deferred<HubProbe>();
  const reconciled = deferred<void>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  native.hubOpen.mockRejectedValueOnce({ code: "hub_refused" }).mockReturnValueOnce(slow.promise);
  reconcile.mockImplementation(async (accept) => {
    await reconciled.promise;
    accept({ hubs: [hubs[1]], hubLayouts: {} });
  });
  const flight = census.refresh();
  await settle();
  expect(reconcile).not.toHaveBeenCalled();
  slow.resolve(probe);
  await settle();
  expect(reconcile).toHaveBeenCalledTimes(1);
  expect(state.hubSessions.slow.sessions).toEqual([session]);
  expect(state.censusBusy).toBe(true);
  reconciled.resolve();
  await flight;
  expect(state.hubs).toEqual([hubs[1]]);
  expect(state.hubSessions).toEqual({});
  expect(state.hubLayouts).toEqual({});
  expect(state.banner).toBeTruthy();
  expect(state.censusBusy).toBe(false);
  ssh.resolve(reports);
  await settle();
  expect(state.reports).toEqual(reports);
  expect(state.hubSessions).toEqual({});
});

it("keeps a completed Hub visible when the direct census fails after the refresh ended", async () => {
  const ssh = deferred<ServerReport[]>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  await census.refresh();
  expect(state.hubSessions.fast.reachable).toBe(true);
  expect(state.censusBusy).toBe(false);
  ssh.reject(new Error("SSH catalog failed"));
  await settle();
  expect(state.hubSessions.fast.reachable).toBe(true);
  expect(state.banner).toContain("SSH catalog failed");
  expect(state.censusBusy).toBe(false);
});

it("keeps the spinner until the last explicit read ends, when a computer is paired during a direct census", async () => {
  state = { ...state, hubs: [] };
  const ssh = deferred<ServerReport[]>();
  const slow = deferred<HubProbe>();
  native.takeSessionCensus.mockReturnValueOnce(ssh.promise);
  void census.refresh();
  await settle();
  state = { ...state, hubs: [hubs[1]] };
  native.hubOpen.mockReturnValueOnce(slow.promise);
  void census.refresh();
  await settle();
  ssh.resolve(reports);
  await settle();
  expect(state.reports).toEqual(reports);
  expect(state.censusBusy).toBe(true);
  slow.resolve(probe);
  await settle();
  expect(state.censusBusy).toBe(false);
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);
});

it("arms the background poll two seconds after an explicit read ends, not when it begins", async () => {
  // As on Home, where every publish redraws and syncs the poll.
  publish.mockImplementation((patch) => { state = { ...state, ...patch }; census.sync(); });
  const slow = deferred<HubProbe>();
  native.hubOpen.mockImplementation((id) => id === "slow" ? slow.promise : Promise.resolve(probe));
  void census.refresh();
  await vi.advanceTimersByTimeAsync(1_900);
  slow.resolve(probe);
  await settle();
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
});

it("reads for the incoming card ten seconds after the last Hub answers, without running the list", async () => {
  const start = Date.now();
  const timed = { ...probe, now_unix_ms: start, sessions: [{ ...session, presentation: { workingSinceMs: start } }] };
  native.hubOpen.mockResolvedValue(timed);
  await census.hubs();
  const clock = state.hubSessions.fast.turnClock!;
  const slow = deferred<HubProbe>();
  native.hubOpen.mockResolvedValueOnce(timed).mockReturnValueOnce(slow.promise);
  census.finishAt(start + 3_000);
  home = false;
  incoming = true;
  census.sync();
  publish.mockClear();
  hubAnswered.mockClear();
  await vi.advanceTimersByTimeAsync(9_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(publish).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  await vi.advanceTimersByTimeAsync(12_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  slow.resolve({ ...timed, sessions: [] });
  await settle();
  expect(publish).toHaveBeenCalledWith(expect.objectContaining({ hubSessions: state.hubSessions }), true, false);
  await vi.advanceTimersByTimeAsync(9_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(6);
  expect(clock.now()).toBe(start);
  expect(hubAnswered).not.toHaveBeenCalled();
});

it("switches a pending read both ways from the same answer and keeps Home on two seconds", async () => {
  state.hubs = [hubs[0]];
  await census.hubs();
  await vi.advanceTimersByTimeAsync(1_500);
  home = false;
  incoming = true;
  census.sync();
  await vi.advanceTimersByTimeAsync(8_499);
  census.sync();
  expect(native.hubOpen).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(4_000);
  home = true;
  incoming = false;
  census.sync();
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  await vi.advanceTimersByTimeAsync(1_999);
  expect(native.hubOpen).toHaveBeenCalledTimes(3);
  await vi.advanceTimersByTimeAsync(1);
  expect(native.hubOpen).toHaveBeenCalledTimes(4);
  await vi.advanceTimersByTimeAsync(1_000);
  home = false;
  incoming = true;
  census.sync();
  await vi.advanceTimersByTimeAsync(500);
  home = true;
  incoming = false;
  census.sync();
  await vi.advanceTimersByTimeAsync(500);
  expect(native.hubOpen).toHaveBeenCalledTimes(5);
});

it("cancels a pending card read while the page is hidden", async () => {
  home = false;
  incoming = true;
  census.sync();
  await vi.advanceTimersByTimeAsync(10_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
  try {
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(30_000);
    expect(native.hubOpen).toHaveBeenCalledTimes(2);
  } finally {
    visibility.mockRestore();
  }
});

it("reconciles a refusal an older ask brings back after a newer answer was shown", async () => {
  state = { ...state, hubs: [hubs[0]] };
  const older = deferred<HubProbe>();
  native.hubOpen.mockReturnValueOnce(older.promise).mockResolvedValueOnce(probe);
  void census.refresh();
  await settle();
  await vi.advanceTimersByTimeAsync(1_500);
  await census.refresh();
  expect(state.hubSessions.fast.sessions).toEqual([session]);
  older.reject({ code: "hub_refused" });
  await settle();
  expect(reconcile).toHaveBeenCalledTimes(1);
  expect(state.banner).toBeTruthy();
});

it("ends a read that joined the poll's refused ask only once the poll's reconcile has", async () => {
  state = { ...state, hubs: [hubs[0]] };
  await census.refresh();
  const refused = deferred<HubProbe>();
  const reconciled = deferred<void>();
  native.hubOpen.mockReturnValueOnce(refused.promise);
  reconcile.mockImplementation(async (accept) => {
    await reconciled.promise;
    accept({ hubs: [] });
  });
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  let joined = false;
  void census.hubs().then(() => { joined = true; });
  await settle();
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  refused.reject({ code: "hub_refused" });
  await settle();
  expect(reconcile).toHaveBeenCalledTimes(1);
  expect(joined).toBe(false);
  reconciled.resolve();
  await settle();
  expect(joined).toBe(true);
  expect(state.hubs).toEqual([]);
});

it("orders a Hub's answers by when they were asked for, not by the clock", async () => {
  state = { ...state, hubs: [hubs[0]] };
  await census.refresh();
  vi.setSystemTime(Date.now() - 3_600_000);
  native.hubOpen.mockResolvedValueOnce({ ...probe, sessions: [{ ...session, session_id: "later" }] });
  await census.refresh();
  expect(state.hubSessions.fast.sessions.map((row) => row.session_id)).toEqual(["later"]);
});

it("asks the Hubs again for a read after this phone changed something, joining no earlier ask", async () => {
  state = { ...state, hubs: [hubs[0]] };
  const before = deferred<HubProbe>();
  native.hubOpen
    .mockReturnValueOnce(before.promise)
    .mockResolvedValueOnce({ ...probe, sessions: [{ ...session, session_id: "changed" }] });
  void census.refresh();
  await settle();
  await census.hubs({ fresh: true });
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(state.hubSessions.fast.sessions.map((row) => row.session_id)).toEqual(["changed"]);
  before.resolve(probe);
  await settle();
  expect(state.hubSessions.fast.sessions.map((row) => row.session_id)).toEqual(["changed"]);
});

it("hands a computer's servers back to the phone's census when it stops answering, once", async () => {
  state = { ...state, hubs: [hubs[0]] };
  await census.refresh();
  expect(state.hubSessions.fast.reachable).toBe(true);
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);

  native.hubOpen.mockRejectedValue({ code: "hub_computer_offline" });
  await census.hubs();
  await settle();
  expect(state.hubSessions.fast.reachable).toBe(false);
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);

  await census.hubs();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
});

it("hands boxes back to a census that starts after, even while one that left them to the computer runs", async () => {
  state = { ...state, hubs: [hubs[0]] };
  await census.refresh();
  const running = deferred<ServerReport[]>();
  const failing = deferred<HubProbe>();
  native.takeSessionCensus.mockReturnValueOnce(running.promise);
  native.hubOpen.mockReturnValueOnce(failing.promise);
  void census.refresh();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
  failing.reject({ code: "hub_computer_offline" });
  await settle();
  running.resolve(reports);
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(3);
});

it("hands a box back when the computer answers but no longer lists sessions on it", async () => {
  state = { ...state, hubs: [hubs[0]] };
  native.hubOpen.mockResolvedValueOnce({ ...probe, sessions: [session, { ...session, session_id: "far", box_id: "far-box" }] });
  await census.refresh();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(1);

  native.hubOpen.mockResolvedValueOnce(probe);
  await census.hubs();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);

  await census.hubs();
  await settle();
  expect(native.takeSessionCensus).toHaveBeenCalledTimes(2);
});

it("records offline_since_unix_ms only on hub_computer_offline, keeps it across unreachable, and clears it on answer (#2537)", async () => {
  state = { ...state, hubs: [hubs[0]] };
  native.hubOpen.mockRejectedValueOnce({ code: "hub_unreachable" });
  await census.hubs({ fresh: true });
  expect(state.hubs[0].offline_since_unix_ms).toBeUndefined();

  native.hubOpen.mockRejectedValueOnce({ code: "hub_computer_offline" });
  await census.hubs({ fresh: true });
  const firstOffline = state.hubs[0].offline_since_unix_ms;
  expect(typeof firstOffline).toBe("number");

  native.hubOpen.mockRejectedValueOnce({ code: "hub_computer_offline" });
  vi.setSystemTime(Date.now() + 5_000);
  await census.hubs({ fresh: true });
  expect(state.hubs[0].offline_since_unix_ms).toBe(firstOffline);

  native.hubOpen.mockRejectedValueOnce({ code: "hub_unreachable" });
  await census.hubs({ fresh: true });
  expect(state.hubs[0].offline_since_unix_ms).toBe(firstOffline);

  native.hubOpen.mockResolvedValueOnce(probe);
  await census.hubs({ fresh: true });
  expect(state.hubs[0].offline_since_unix_ms).toBeUndefined();
});

it("keeps an idle terminal chat's clock out of list comparisons", async () => {
  state.hubs = [hubs[0]];
  const chat = { ...probe, sessions: [{ ...session, conversation: true }] };
  native.hubOpen.mockResolvedValueOnce({ ...chat, now_unix_ms: Date.now() });
  await census.hubs();
  const clock = state.hubSessions.fast.turnClock!;
  expect(clock.attachedNow()).toBe(Date.now());
  publish.mockClear();
  native.hubOpen.mockResolvedValueOnce(chat);
  await vi.advanceTimersByTimeAsync(2_000);
  expect(publish).not.toHaveBeenCalled();
  expect(clock.attachedNow()).toBeUndefined();
});

it("never publishes a clock-only answer, and waits for a post-return read even if an old one lands", async () => {
  state.hubs = [hubs[0]];
  const start = Date.now();
  const timed = (now_unix_ms?: number) => ({
    ...probe, now_unix_ms, sessions: [{ ...session, presentation: { workingSinceMs: start } }],
  });
  native.hubOpen.mockResolvedValue(timed(start));
  await census.hubs();
  const clock = state.hubSessions.fast.turnClock!;
  expect(clock.now()).toBe(start);
  const late = deferred<HubProbe>();
  native.hubOpen.mockReturnValueOnce(late.promise);
  await vi.advanceTimersByTimeAsync(2_000);
  window.dispatchEvent(new Event("pagehide"));
  await vi.advanceTimersByTimeAsync(60_000);
  const fresh = deferred<HubProbe>();
  native.hubOpen.mockReturnValueOnce(fresh.promise);
  window.dispatchEvent(new Event("pageshow"));
  publish.mockClear();
  late.resolve(timed(start + 10_000));
  await settle();
  expect(clock.now()).toBe(start + 2_000);
  fresh.resolve(timed(start + 62_000));
  await settle();
  expect(clock.now()).toBe(start + 62_000);
  native.hubOpen.mockResolvedValueOnce(timed());
  await vi.advanceTimersByTimeAsync(2_000);
  expect(clock.now()).toBeUndefined();
  expect(publish).not.toHaveBeenCalled();
});

it("redraws once at the Work deadline without polling or asking a Hub", () => {
  state.hubs = [];
  const at = Date.now() + 60_000;
  for (let i = 0; i < 300; i++) census.finishAt(at);
  expect(vi.getTimerCount()).toBe(1);
  vi.advanceTimersByTime(59_999);
  expect(publish).not.toHaveBeenCalled();
  vi.advanceTimersByTime(1);
  expect(publish.mock.calls).toEqual([[{}, true, true]]);
  expect(vi.getTimerCount()).toBe(0);
  expect(native.hubOpen).not.toHaveBeenCalled();
  census.finishAt(at + 1_000);
  census.finishAt(undefined);
  expect(vi.getTimerCount()).toBe(0);
  census.finishAt(at + 1_000);
  census.dispose();
  expect(vi.getTimerCount()).toBe(0);
});

it("catches up on returning to Work when the day elapsed in the background", () => {
  state.hubs = [];
  census.finishAt(Date.now() + 60_000);
  window.dispatchEvent(new Event("pagehide"));
  expect(vi.getTimerCount()).toBe(0);
  vi.advanceTimersByTime(120_000);
  expect(publish).not.toHaveBeenCalled();
  window.dispatchEvent(new Event("pageshow"));
  expect(publish.mock.calls).toEqual([[{}, true, true]]);
  expect(vi.getTimerCount()).toBe(0);
});

it("shows a failed server once after an empty list and a good server, even much later", async () => {
  state = { ...state, hubs: [hubs[0]] };
  census.paired({ ...probe, sent_server_key: true });
  await census.hubs();
  expect(state.banner).toBeUndefined();
  native.hubOpen.mockResolvedValue({ ...probe, host_labels_revision: 1 });
  native.listServers.mockResolvedValue({ servers: [{ id: "good", label: "Good" }] });
  await vi.advanceTimersByTimeAsync(2_000);
  expect(state.servers?.map((row) => row.id)).toEqual(["good"]);
  expect(state.banner).toBeUndefined();
  vi.setSystemTime(Date.now() + 60 * 60_000);
  native.hubOpen.mockResolvedValue({ ...probe, failed_servers: [{ id: "server", label: "Builder" }] });
  await vi.advanceTimersByTimeAsync(2_000);
  expect(state.banner).toMatchObject({ title: expect.stringContaining("Builder") });
  state = { ...state, banner: undefined };
  await vi.advanceTimersByTimeAsync(2_000);
  expect(state.banner).toBeUndefined();
});

it("names only what still fails once Home is in front again, and only once", async () => {
  state = { ...state, hubs: [hubs[0]] };
  census.paired({ ...probe, sent_server_key: true });
  const fails = (...labels: string[]) => native.hubOpen.mockResolvedValue({
    ...probe, failed_servers: labels.map((label) => ({ id: label, label })),
  });
  // An agent is open, and its conversation needs the listing too.
  front = false;
  fails("Builder");
  await census.hubs();
  fails("Builder", "Runner");
  await vi.advanceTimersByTimeAsync(2_000);
  expect(native.hubOpen).toHaveBeenCalledTimes(2);
  expect(state.banner).toBeUndefined();
  fails("Runner");
  front = true;
  await vi.advanceTimersByTimeAsync(2_000);
  expect(state.banner).toMatchObject({ title: expect.stringContaining("Runner") });
  front = false;
  state = { ...state, banner: undefined };
  await vi.advanceTimersByTimeAsync(2_000);
  front = true;
  await vi.advanceTimersByTimeAsync(2_000);
  expect(state.banner).toBeUndefined();
});

it("updates the server list and drops withdrawn sessions when a computer changes its grants", async () => {
  const row: ServerRow = {
    id: "ssh", label: "Build", host: "build.local", port: 22, username: "dev",
    host_key_fingerprint: "SHA256:k", paired: true, attach_key_confinement: "forced_command",
    has_attach_key: true, has_list_key: true,
  };
  native.hubOpen.mockResolvedValue({ ...probe, host_labels_revision: 1 });
  native.listServers.mockResolvedValueOnce({ servers: [row] });
  await census.hubs();
  expect(state.servers).toEqual([row]);
  await census.refresh();
  await settle();
  expect(state.serverListings.ssh.sessions).toEqual([session]);
  const slow = deferred<ServerReport[]>();
  native.takeSessionCensus.mockReturnValueOnce(slow.promise);
  await census.refresh();
  native.hubOpen.mockResolvedValue({ ...probe, host_labels_revision: 2 });
  await census.hubs();
  slow.resolve(reports);
  await settle();
  expect(state.servers).toEqual([]);
  expect(state.reports).toEqual([]);
  expect(state.serverListings).toEqual({});
  expect(state.hostChecks).toEqual({});
});

it("reloads stored hubs and servers level-triggered without clearing banner or reverting on overlapping reads (#2690)", async () => {
  const hostAccount = { user: "dev", host_key_fingerprints: ["SHA256:k"] };
  const laptop = { id: "laptop", box_label: "MacBook", endpoint: "qa", relay_offered: true };
  const hostHub = { id: "host", box_label: "Old Host", endpoint: "qa", relay_offered: true, account: hostAccount };
  const serverRow = (label: string): ServerRow => ({
    id: "ssh", label, host: "build.local", port: 22, username: "dev",
    host_key_fingerprint: "SHA256:k", paired: true, attach_key_confinement: "forced_command",
    has_attach_key: true, has_list_key: true,
  });
  state = {
    ...state,
    banner: "Keep this notice",
    hubs: [laptop, hostHub],
    servers: [serverRow("Old SSH")],
    reports: [{ server_id: "ssh", server_label: "Old SSH", outcome: { state: "listed", sessions: [session] } }],
    hubSessions: {
      host: {
        hubId: "host",
        hubLabel: "Old Host",
        reachable: true,
        account: hostAccount,
        sessions: [{ ...session, box_id: "this-laptop", box_label: "Old Host" }],
      },
    },
  };
  native.hubOpen.mockImplementation(async (id: string) =>
    id === "laptop"
      ? { ...probe, id: "laptop", box_label: "MacBook", host_labels_revision: 1 }
      : { ...probe, id: "host", box_label: "Old Host", sessions: [{ ...session, box_id: "this-laptop", box_label: "Old Host" }], host_labels_revision: 1 },
  );
  native.hubList.mockResolvedValue([laptop, { ...hostHub, box_label: "Renamed Build Box" }]);
  native.listServers.mockResolvedValue({ servers: [serverRow("Renamed Build Box")] });

  // Background 2s poll reloads stored lists without clearing banner or calling reconcile.
  census.sync();
  await vi.advanceTimersByTimeAsync(2_000);

  expect(reconcile).not.toHaveBeenCalled();
  expect(native.hubList).toHaveBeenCalledTimes(1);
  expect(native.listServers).toHaveBeenCalledTimes(1);
  expect(state.banner).toBe("Keep this notice");
  expect(state.hubs[1].box_label).toBe("Renamed Build Box");
  expect(state.servers?.[0].label).toBe("Renamed Build Box");
  expect(state.hubSessions.host.hubLabel).toBe("Renamed Build Box");
  expect(state.hubSessions.host.sessions[0].box_label).toBe("Renamed Build Box");
  expect(state.reports?.[0].server_label).toBe("Renamed Build Box");

  // Seeing the same revision again does not reload lists again.
  await census.hubs({ fresh: true });
  expect(native.hubList).toHaveBeenCalledTimes(1);

  // Overlapping read started before a rename still publishes the latest HubRow label,
  // never reverting hubLabel back to "Renamed Build Box" when the new probe finishes.
  const overlappingHost = deferred<HubProbe>();
  const holdReload = deferred<void>();
  let hostCalls = 0;
  native.hubOpen.mockImplementation((id: string) => {
    if (id === "laptop") {
      return Promise.resolve({ ...probe, id: "laptop", box_label: "MacBook", host_labels_revision: 2 });
    }
    hostCalls += 1;
    if (hostCalls === 1) {
      return Promise.resolve({
        ...probe, id: "host", box_label: "Final Name",
        sessions: [{ ...session, box_id: "this-laptop", box_label: "Final Name" }],
        host_labels_revision: 2,
      });
    }
    return overlappingHost.promise;
  });
  native.hubList.mockImplementationOnce(async () => {
    await holdReload.promise;
    return [laptop, { ...hostHub, box_label: "Final Name" }];
  });
  native.listServers.mockResolvedValueOnce({ servers: [serverRow("Final Name")] });

  const first = census.hubs({ fresh: true });
  await settle();
  const second = census.hubs({ fresh: true });
  await settle();
  holdReload.resolve();
  await first;
  overlappingHost.resolve({
    ...probe, id: "host", box_label: "Final Name",
    sessions: [{ ...session, box_id: "this-laptop", box_label: "Final Name" }],
    host_labels_revision: 2,
  });
  await second;
  expect(state.hubSessions.host.hubLabel).toBe("Final Name");
  expect(state.hubSessions.host.sessions[0].box_label).toBe("Final Name");
  expect(state.reports?.[0].server_label).toBe("Final Name");
});

it("refreshes the waiting queue on every catalog poll even when the catalog is unchanged, on app return, and while the detail sheet is open", async () => {
  census.dispose();
  const quietHub = { id: "studio", box_label: "Studio", endpoint: "qa", relay_offered: true };
  const quietProbe: HubProbe = {
    ...probe,
    id: "studio",
    box_label: "Studio",
    agent_spawn: { version: 1, capabilities: ["agent_spawn.start.v1", QUEUE_CAPABILITY] },
  };
  native.hubOpen.mockResolvedValue(quietProbe);
  state = {
    hubs: [quietHub],
    hubSessions: {},
    hubErrors: {},
    hubLayouts: {},
    serverListings: {},
    hostChecks: {},
    censusBusy: false,
  };

  const baseRoom = {
    workingAgents: 4,
    maxWorking: 4,
    configuredMaxWorking: null,
    autoMaxWorking: 4,
    loadLevel: "normal",
    memoryLevel: "normal",
  };
  const makeQueued = (queueId: string, position: number, title: string) => ({
    queueId,
    idempotencyKey: `key-${queueId}`,
    position,
    title,
    projectName: "atlas",
    providerId: "claude",
    accountName: "Work",
    model: "claude-sonnet-4-5",
    effort: null,
    permissionMode: "require_approvals",
    notePreview: "Task body",
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    waitReason: { kind: "computer_busy", workingAgents: 4, maxWorking: 4, loadCritical: false, memoryCritical: false },
    canStartNow: true,
    unreadable: false,
  });

  let queueAnswer = [makeQueued("q-1", 1, "First"), makeQueued("q-2", 2, "Second")];
  const queueList = vi.fn(async () => ({
    hub_agent_spawn_version: 1 as const,
    result: { schemaVersion: 1, items: queueAnswer, room: baseRoom },
  }));
  const queueGet = vi.fn(async () => ({
    hub_agent_spawn_version: 1 as const,
    result: { schemaVersion: 1, item: { ...queueAnswer[1], note: "Full second task" }, room: baseRoom },
  }));
  const queue = createWorkQueueController({
    list: queueList,
    get: queueGet,
    startNow: vi.fn(),
    reorder: vi.fn(),
    remove: vi.fn(),
    undo: vi.fn(),
    refreshHubs: vi.fn(async () => {}),
    showFolderQuestion: vi.fn(),
    report: vi.fn(),
    error: vi.fn(),
    changed: vi.fn(),
  });

  // Wire ONLY through createSessionCensus (never calling queue.observe directly).
  census = createSessionCensus({
    root,
    current: () => state,
    epoch: () => epoch,
    home: () => true,
    homeInFront: () => true,
    detached: () => census.dispose(),
    publish,
    reconcile,
    hubAnswered: (sessions, errors, force) => queue.observe(Object.values(sessions), errors, force),
  });

  await census.hubs();
  await settle();
  expect(queueList).toHaveBeenCalledTimes(1);
  expect(queue.entries().map((entry) => entry.item.queueId)).toEqual(["q-1", "q-2"]);

  // Open the detail sheet on #2; on a quiet computer the catalog stays identical,
  // yet the next 2s census poll refreshes the queue and updates the open sheet to #1.
  const secondKey = queue.entries()[1].key;
  queue.openDetail(secondKey);
  await settle();
  expect(queue.openDetailModel()?.entry.item.position).toBe(2);

  publish.mockClear();
  queueAnswer = [makeQueued("q-2", 1, "Second")];
  await vi.advanceTimersByTimeAsync(2_000);
  await settle();
  expect(publish).not.toHaveBeenCalled();
  expect(queueList).toHaveBeenCalledTimes(2);
  expect(queue.openDetailModel()?.entry.item.position).toBe(1);

  // Returning to the app via visibilitychange refreshes the queue immediately.
  queueAnswer = [makeQueued("q-2", 1, "Second"), makeQueued("q-3", 2, "Added while away")];
  Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
  Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
  await settle();
  expect(queueList).toHaveBeenCalledTimes(3);
  expect(queue.entries().map((entry) => entry.item.queueId)).toEqual(["q-2", "q-3"]);

  queue.dispose();
});
