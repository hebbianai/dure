import { afterEach, expect, it, vi } from "vitest";
import { createAccountSheetFlow } from "./accountSheetFlow";
import { type AccountSheet, renderAccountSheet } from "./accountSwitchView";
import type { RowRoute, UnifiedRow } from "./allSessions";
import { type HubRow, ipc } from "./ipc";
import { providerMoveCommands } from "./providerMoveWire";
import type { SessionAccountOutcome } from "./sessionAccountWire";

vi.mock("./accountSwitchView", () => ({ renderAccountSheet: vi.fn(() => document.createElement("div")) }));

const work = { account_id: "work", current: true, pending: false };
const spare = { account_id: "spare", current: false, pending: false };
const before = [work, spare];
const after = [{ ...work, current: false }, { ...spare, current: true }];
const switched = { outcome: "switched", accounts: after, session_id: "next", code: null, detail: null } as const;
const login = { account_id: "other", selectable: true };
const offer = { agent_id: "agent", from_provider: "claude", to_provider: "codex", after: "waits_for_message", logins: [login] };
const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

afterEach(() => vi.restoreAllMocks());

async function harness() {
  const read = vi.spyOn(ipc, "hubSessionAccounts").mockResolvedValue({ outcome: "listed", accounts: before, code: null, detail: null });
  const change = vi.spyOn(ipc, "hubSwitchSessionAccount").mockResolvedValue(switched);
  const move = vi.spyOn(providerMoveCommands, "hubProviderMove").mockResolvedValue({ outcome: "listed", offer });
  const refresh = vi.fn(async () => {});
  let sheet: AccountSheet | undefined;
  const show = vi.fn((next?: AccountSheet) => { sheet = next; });
  const flow = createAccountSheetFlow({
    current: () => sheet, show, refresh, bindBack: (back) => back, showFolderQuestion: vi.fn(),
    hubs: () => [{ id: "hub", box_label: "Laptop" } as HubRow],
  });
  const open = async (key = "old") => {
    flow.offer({ key, sessionId: key, title: key } as UnifiedRow, [{
      unique: true, hub: { reachable: true, hubId: "hub" },
      session: { provider_id: "claude", presentation: { account: {}, providerMove: true } },
    } as RowRoute])!();
    await tick();
  };
  function actions() {
    flow.view(sheet!);
    return vi.mocked(renderAccountSheet).mock.lastCall![1];
  }
  function press(choice = spare) {
    actions().choose(choice);
    actions().confirm();
  }
  await open();
  return { open, actions, press, current: () => sheet, show, read, change, move, refresh };
}

it("changes the list and session together, keeps the other provider and moves from the new session", async () => {
  const { press, actions, current, show, move } = await harness();
  move.mockImplementation(async (_, input) => input.sessionId === "next" ? { outcome: "listed", offer } : { outcome: "refused", code: "session_missing" });
  press();
  await tick();
  for (const [sheet] of show.mock.calls) {
    if (sheet?.stage.kind === "ready") expect(sheet.sessionId).toBe(sheet.stage.accounts === after ? "next" : "old");
  }
  expect(move).toHaveBeenLastCalledWith("hub", { kind: "read", sessionId: "next" });
  expect(current()?.stage).toMatchObject({ accounts: after, move: { kind: "offer", offer } });
  actions().chooseMove(login);
  actions().confirmMove();
  expect(move).toHaveBeenLastCalledWith("hub", expect.objectContaining({ kind: "move", sessionId: "next" }));
});

it("sends the second switch and the read after a stale confirmation to the current session", async () => {
  const { press, read, change, current } = await harness();
  const outside = { ...after[0], outside_project: "P", outside_project_confirm: { agent_id: "agent", project_id: "p", project_name: "P", set_tag: "tag" } };
  change.mockResolvedValueOnce({ ...switched, accounts: [outside, after[1]] })
    .mockResolvedValueOnce({ outcome: "refused", accounts: [], code: "project_accounts_not_allowed", detail: null });
  press();
  await tick();
  read.mockResolvedValueOnce({ outcome: "listed", accounts: after, code: null, detail: null });
  press(outside);
  await tick();
  expect(change.mock.calls[1][1]).toBe("next");
  expect(read).toHaveBeenLastCalledWith("hub", "next");
  expect(current()?.stage).toMatchObject({ confirm: after[0] });
});

it("retries a lost answer under the original name and accepts its replacement session", async () => {
  const { press, change, current } = await harness();
  change.mockRejectedValueOnce(new Error("lost"));
  press();
  await tick();
  press();
  await tick();
  expect(change.mock.calls[1]).toEqual(change.mock.calls[0]);
  expect(current()).toMatchObject({ sessionId: "next", stage: { accounts: after } });
});

it.each([
  { session_id: undefined, accounts: after },
  { session_id: "next", accounts: [] },
])("keeps the session without a matching list and ID ($session_id)", async (fields) => {
  const { press, change, current, move } = await harness();
  change.mockResolvedValueOnce({ ...switched, ...fields });
  press();
  await tick();
  expect(current()).toMatchObject({ sessionId: "old", stage: { accounts: fields.accounts.length ? after : before } });
  expect(move).toHaveBeenLastCalledWith("hub", { kind: "read", sessionId: "old" });
});

it.each([undefined, "another", "old"])("leaves the sheet alone after closing it or reopening it for %s, and still reads the rows again", async (key) => {
  const { press, change, show, open, refresh, move } = await harness();
  let finish!: (answer: SessionAccountOutcome) => void;
  change.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  press();
  show(undefined);
  if (key) await open(key);
  show.mockClear();
  move.mockClear();
  finish(switched);
  await tick();
  expect(show).not.toHaveBeenCalled();
  expect(refresh).toHaveBeenCalledOnce();
  expect(move).not.toHaveBeenCalled();
});
