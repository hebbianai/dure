import { beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { agentRemoveRefusalText, createAgentRemover, createRemovalPrompt, removableAgentOf, type RemoveConfirmState, renderRemoveAgentConfirm } from "./agentRemove";
import { type AgentRemoveOutcome, agentRemoveCommands } from "./agentRemoveWire";
import { type HubSessions, routesForRow } from "./allSessions";
import { createApprovalGate } from "./approvalGate";
import type { BiometricCheck } from "./biometricLock";
import { t } from "./i18n";
import { ipc } from "./ipc";
import { agentBox, keepDraft } from "./personalKept";
import { NEW_CARD_HOLD_MS } from "./requestPress";

function hub(reachable: boolean, removable?: boolean, agentId?: string): HubSessions {
  return {
    hubId: "hub-1",
    hubLabel: "MacBook",
    reachable,
    sessions: [
      {
        session_id: "sess-1",
        workspace_id: "ws-1",
        terminal_epoch: "ep-1",
        lifecycle: "ready",
        ready: true,
        provider_id: "claude",
        box_id: "this-laptop",
        box_label: "MacBook",
        presentation: {
          ...(agentId ? { agentId } : {}),
          ...(removable !== undefined ? { removable } : {}),
        },
      } as HubSessions["sessions"][number],
    ],
  };
}

describe("removableAgentOf", () => {
  it("returns the removal target only when a reachable computer advertises removable", () => {
    const target = (hub: HubSessions) => removableAgentOf(routesForRow({ census: [], hubs: [hub] }, "sess-1"), {
      title: "worker-1",
      source: { kind: "hub", hubId: hub.hubId, hubLabel: hub.hubLabel, reachable: hub.reachable, session: hub.sessions[0] },
    });
    expect(target(hub(true, true, "agent-1"))).toEqual({
      hubId: "hub-1",
      agentId: "agent-1",
      sessionId: "sess-1",
      source: expect.objectContaining({ id: "hub-1", boxId: "this-laptop" }),
      title: "worker-1",
    });
    expect(target(hub(true, false, "agent-1"))).toBeUndefined();
    expect(target(hub(true, undefined, "agent-1"))).toBeUndefined();
    expect(target(hub(false, true, "agent-1"))).toBeUndefined();
    expect(target(hub(true, true, undefined))).toBeUndefined();
  });

  it("maps refusal codes to localized user copy", () => {
    expect(agentRemoveRefusalText("source_retained")).toBe(t("agentRemove.refused.sourceRetained"));
    expect(agentRemoveRefusalText("agent_unknown")).toBe(t("agentRemove.refused.agentUnknown"));
    expect(agentRemoveRefusalText("not_removable")).toBe(t("agentRemove.refused.notRemovable"));
    expect(agentRemoveRefusalText("screen_unreachable")).toBe(t("hub.refused.screenUnreachable"));
    expect(agentRemoveRefusalText(null)).toBe(t("agentRemove.refused.unknown"));
  });
});

describe("Chat removal", () => {
  const source = { kind: "hub" as const, id: "hub-1", label: "Laptop", place: "account-1", boxId: "box", holder: undefined };
  const chat = { hubId: source.id, agentId: "agent-1", title: "worker", sessionId: "session", source, chat: source };
  const actions = { confirm: vi.fn(), cancel: vi.fn() };
  const warning = async () => {
    let target: RemoveConfirmState = chat;
    await createRemovalPrompt({
      current: () => target, show: (next) => { target = next; }, hasDraft: () => false, rows: () => [], open: vi.fn(),
    })(chat);
    const dialog = renderRemoveAgentConfirm(target, actions);
    expect(dialog.querySelector<HTMLButtonElement>(".confirm-dialog__button--confirm")?.disabled).toBe(!!target.unsent);
    return dialog.querySelector(".confirm-dialog__lead")?.textContent;
  };

  it("checks the queue without marking Chat seen and only reads this account's saved draft", async () => {
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({
      outcome: "timeline", timeline: { provider_id: "claude", items: [], latest: 0, history_complete: true, pending: [], queued: [] },
    });
    onTestFinished(() => { read.mockRestore(); localStorage.clear(); });
    const save = (id: string, text: string) => keepDraft(localStorage, id, agentBox(chat.sessionId), { text }, () => true);
    save(source.id, "Another account");
    save(source.place, "   ");
    expect(await warning()).toBeUndefined();
    expect(read).toHaveBeenCalledWith(source.id, { boxId: source.boxId, agentId: chat.sessionId }, undefined, 1);
    save(source.place, "Remember me");
    expect(await warning()).toContain("lose your draft.");
  });

  it("ignores a late queue read after Cancel", async () => {
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockResolvedValue({ outcome: "unknown" });
    onTestFinished(() => { read.mockRestore(); });
    const show = vi.fn();
    await createRemovalPrompt({ current: () => undefined, show, hasDraft: () => false, rows: () => [], open: vi.fn() })(chat);
    expect(show).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ ...chat, checking: "reading" }));
  });

  it("says when the queue length is unknown or the list of previews may be truncated", async () => {
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockRejectedValueOnce(new Error("unreachable"))
      .mockResolvedValueOnce({ outcome: "refused", code: "remote_unsupported" });
    onTestFinished(() => { read.mockRestore(); });
    expect(await warning()).toContain("lose any unsent messages.");
    expect(await warning()).toContain("lose any unsent messages.");
    for (const [count, label] of [[1, "1 unsent message"], [32, "32+ unsent messages"]] as const) {
      read.mockResolvedValueOnce({ outcome: "timeline", timeline: { provider_id: "claude", items: [], latest: 0,
        history_complete: true, pending: [], queued: Array.from({ length: count }, () => ({ preview: "Message" })) } });
      expect(await warning()).toContain(`lose ${label}.`);
    }
  });

  it("allows only Cancel while checking, and never checks a terminal or failed start", () => {
    const checking = renderRemoveAgentConfirm({ ...chat, checking: "reading" }, actions);
    expect([...checking.querySelectorAll("button")].map((button) => button.disabled)).toEqual([false, true]);
    const { hubId, agentId, title } = chat;
    for (const target of [{ ...chat, chat: undefined }, { hubId, agentId, title, startFailedAtMs: 3 }]) {
      const dialog = renderRemoveAgentConfirm(target, actions);
      expect(dialog.querySelector(".confirm-dialog__lead")).toBeNull();
      expect(dialog.querySelector("button:disabled")).toBeNull();
    }
  });

  it("waits a second to explain a slow read, then keeps the warning during a recheck", async () => {
    vi.useFakeTimers();
    const read = vi.spyOn(ipc, "hubAgentChatTimeline").mockImplementation(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1100));
      return { outcome: "timeline", timeline: { provider_id: "claude", items: [], latest: 0, history_complete: true,
        pending: [], queued: [{ preview: "One" }] } };
    });
    onTestFinished(() => { read.mockRestore(); vi.useRealTimers(); });
    let target: RemoveConfirmState = chat;
    const lead = () => renderRemoveAgentConfirm(target, actions).querySelector(".confirm-dialog__lead")?.textContent;
    const opening = createRemovalPrompt({
      current: () => target, show: (next) => { target = next; }, hasDraft: () => false, rows: () => [], open: vi.fn(),
    })(chat);
    await vi.advanceTimersByTimeAsync(999);
    expect(lead()).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(lead()).toBe(t("agentRemove.confirm.checking"));
    await vi.advanceTimersByTimeAsync(100);
    await opening;
    const warning = lead();
    expect(warning).toContain("lose 1 unsent message.");
    const confirm = vi.fn();
    const button = renderRemoveAgentConfirm(target, { cancel: vi.fn(), confirm })
      .querySelector<HTMLButtonElement>(".confirm-dialog__button--confirm")!;
    button.click();
    await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS - 1);
    button.click();
    expect(confirm).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    button.click();
    expect(confirm).toHaveBeenCalledOnce();
    const checking = target.recheck?.();
    await vi.advanceTimersByTimeAsync(1000);
    expect(lead()).toBe(warning);
    await vi.advanceTimersByTimeAsync(100);
    expect(await checking).toBe(true);
  });
});

describe("createAgentRemover", () => {
  const target = { hubId: "hub-1", agentId: "agent-1", sessionId: "sess-1", title: "worker-1",
    source: { kind: "hub" as const, id: "hub-1", label: "Laptop", place: "hub-1", boxId: "this-laptop", holder: undefined } };
  const removed: AgentRemoveOutcome = { removed: true, detail: null, code: null };
  const refused = (code: AgentRemoveOutcome["code"]): AgentRemoveOutcome => ({ removed: false, detail: null, code });
  const sent = vi.spyOn(agentRemoveCommands, "hubRemoveAgent");
  beforeEach(() => void sent.mockReset());

  const setUp = (check: BiometricCheck = "passed", enabled = true) => {
    const confirm = vi.fn(async (): Promise<BiometricCheck> => check);
    const gate = createApprovalGate({ enabled: () => enabled, confirm, refused: vi.fn() });
    let press = 0;
    const port = {
      gate: () => gate,
      newActionId: () => `press-${++press}`,
      describeError: () => "Lost the connection",
      report: vi.fn(),
      finish: vi.fn(),
      hideRemoved: vi.fn(),
      refresh: vi.fn(async () => {}),
      onRefusal: vi.fn(),
    };
    return { confirm, port, remover: createAgentRemover(port) };
  };
  const presses = () => sent.mock.calls.map(([, , actionId]) => actionId);

  it("removes after the owner check, then reads the lists again", async () => {
    const { confirm, port, remover } = setUp();
    sent.mockResolvedValue(removed);
    await remover.remove(target);
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(sent.mock.calls).toEqual([["hub-1", "agent-1", "press-1"]]);
    expect(port.finish).toHaveBeenCalledWith(true);
    expect(port.report).toHaveBeenCalledWith(t("agentRemove.done"));
    expect(port.refresh).toHaveBeenCalledTimes(1);
    expect(port.onRefusal).not.toHaveBeenCalled();
  });

  it.each(["cancelled", "failed"] as const)("sends nothing when the owner check is %s", async (check) => {
    const { port, remover } = setUp(check as BiometricCheck);
    await remover.remove(target);
    expect(sent).not.toHaveBeenCalled();
    expect(port.finish).toHaveBeenCalledWith(false);
    expect(port.refresh).not.toHaveBeenCalled();
    expect(port.report).not.toHaveBeenCalled();
  });

  it("repeats the press while its outcome is unknown, without asking for the owner again", async () => {
    const { confirm, port, remover } = setUp();
    sent.mockRejectedValueOnce(new Error("lost")).mockResolvedValueOnce(refused("screen_silent")).mockResolvedValue(removed);
    for (let press = 0; press < 3; press += 1) await remover.remove(target);
    expect(presses()).toEqual(["press-1", "press-1", "press-1"]);
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(port.onRefusal.mock.calls).toEqual([["Lost the connection"], [t("agentRemove.refused.screenSilent")]]);
    // The outcome is known, so the next one is a new press.
    await remover.remove(target);
    expect(presses()).toEqual(["press-1", "press-1", "press-1", "press-2"]);
    expect(confirm).toHaveBeenCalledTimes(2);
  });

  it("keeps the exact declined folder choice only on the computer's yes", async () => {
    const { port, remover } = setUp();
    const { hubId, agentId, title } = target;
    const hideOnRemove = { "hub-1\nagent-1": '["dm",1]@123' };
    const declined = { hubId, agentId, title, startFailedAtMs: 123, hideOnRemove };
    sent.mockResolvedValueOnce(refused("not_removable")).mockRejectedValueOnce(new Error("lost")).mockResolvedValue(removed);
    await remover.remove(declined);
    await remover.remove(declined);
    expect(port.hideRemoved).not.toHaveBeenCalled();
    await remover.remove(declined);
    expect(port.hideRemoved.mock.calls).toEqual([[hideOnRemove]]);
    expect(presses()).toEqual(["start:123:press-1", "start:123:press-2", "start:123:press-2"]);
  });

  it("says that a failed start is running when the desktop retry won", async () => {
    const { port, remover } = setUp();
    const { hubId, agentId, title } = target;
    sent.mockResolvedValueOnce(refused("source_retained"));
    await remover.remove({ hubId, agentId, title, startFailedAtMs: 123 });
    expect(port.onRefusal).toHaveBeenCalledWith(t("agentRemove.refused.started"));
  });

  it("says that a failed start has changed when its retry failed again", async () => {
    const { port, remover } = setUp();
    const { hubId, agentId, title } = target;
    sent.mockResolvedValueOnce(refused("not_removable")).mockResolvedValueOnce(refused("not_removable"));
    await remover.remove({ hubId, agentId, title, startFailedAtMs: 123 });
    await remover.remove(target);
    expect(port.onRefusal.mock.calls).toEqual([
      [t("agentRemove.refused.startChanged")], [t("agentRemove.refused.notRemovable")],
    ]);
  });

  it("binds a lost failed-start removal to that start across retries and owner checks", async () => {
    const { confirm, remover } = setUp();
    const { hubId, agentId, title } = target;
    const failed = { hubId, agentId, title, startFailedAtMs: 123 };
    sent.mockRejectedValueOnce(new Error("lost")).mockResolvedValue(removed);
    await remover.remove(failed);
    await remover.remove(failed);
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(presses()).toEqual(["start:123:press-1", "start:123:press-1"]);
  });

  it("makes a new press after a refusal, and for another agent", async () => {
    const { remover } = setUp("passed", false);
    sent.mockResolvedValueOnce(refused("source_retained")).mockRejectedValueOnce(new Error("lost")).mockResolvedValue(removed);
    await remover.remove(target);
    await remover.remove(target);
    await remover.remove({ ...target, agentId: "agent-2" });
    expect(presses()).toEqual(["press-1", "press-2", "press-3"]);
  });
});
