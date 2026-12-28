import { describe, expect, it, vi } from "vitest";
import { invoke } from "./invokeCommand";
import { afterDelivery, settleDelivery } from "./chatQueue";
import { handoverSession, newContextPress, contextRequest, readAgentLoad, sendContextRequest, waitsForHandover } from "./agentLoadWire";

vi.mock("./invokeCommand", () => ({ invoke: vi.fn() }));

const line = { episode: "c:1", held_up_seconds: 3240 };
const load = { line, can_handover: true, can_compact: true };
const target = { boxId: "b", agentId: "a" };

describe("agent load on either chat watch", () => {
  it("applies changes, keeps an omitted reading and clears on null", () => {
    const read = readAgentLoad({ agent_load: load });
    expect(read).toEqual(load);
    expect(readAgentLoad({ signal: "changed" }, read)).toBe(read);
    expect(readAgentLoad({ agent_load: null }, read)).toBeUndefined();
    expect(readAgentLoad({})).toBeUndefined();
    expect(readAgentLoad({ agent_load: { line: "often" } })).toBeUndefined();
    expect(readAgentLoad({ agent_load: { line: "messages" } })).toBeUndefined();
  });

  it("keeps the two episode IDs separate and reuses a press across retries", async () => {
    const handover = { episode: "h", state: "uncertain", reason: "unconfirmed" };
    expect(readAgentLoad({ agent_load: { ...load, handover } })).toEqual({ ...load, handover });
    for (const action of ["cancel", "resend", "dismiss"] as const) {
      const episode = action === "dismiss" ? line.episode : handover.episode;
      expect(contextRequest(action, episode)).toEqual({ action, episode });
    }
    for (const action of ["handover", "compact"] as const) {
      const first = newContextPress(action);
      expect(first.action_id).toMatch(/^press-/);
      expect(newContextPress(action).action_id).not.toBe(first.action_id);
      const request = contextRequest(action, "tap-1");
      expect(request).toEqual({ action, action_id: "tap-1" });
      for (let i = 0; i < 2; i++) await sendContextRequest(true, "hub", target, request);
      expect(invoke).toHaveBeenLastCalledWith("hub_agent_context", { id: "hub", input: { ...target, request } });
    }
  });

  it("finds the same agent on a fresh catalog, without selecting an old or ambiguous session", () => {
    const old = { box_id: "b", presentation: { agentId: "a" }, session_id: "old", conversation: true, ready: false };
    const next = { ...old, session_id: "next", ready: true };
    const other = { ...next, box_id: "other" };
    expect(handoverSession([old, other], target)).toBeUndefined();
    expect(handoverSession([old, next, other], target)).toBe(next);
    expect(handoverSession([next, { ...old, ready: true }], target)).toBeUndefined();
    const chat = { box_id: "b", session_id: "a", agent_chat: true, ready: true };
    expect(handoverSession([chat], target)).toBe(chat);
  });

  it("leaves a refused draft in the composer and never resends accepted text", () => {
    const draft = { text: "fixture", target: { terminalEpoch: "t" }, queuedAtMs: 1 };
    const returned = settleDelivery(draft, { kind: "answer", answer: { state: "refused", code: "unavailable" } });
    expect(afterDelivery(draft, draft, returned).returned?.text).toBe(draft.text);
    const held = settleDelivery(draft, { kind: "answer", answer: { state: "waiting" } });
    expect(held).toEqual({ kind: "sent", text: draft.text, waiting: true });
    expect(afterDelivery(draft, draft, held)).toEqual({ sent: draft.text });
  });

  it("never asks an older computer and distinguishes a held send from a refusal", async () => {
    vi.mocked(invoke).mockClear();
    await sendContextRequest(false, "hub", target, contextRequest("compact", "tap"));
    expect(invoke).not.toHaveBeenCalled();
    expect(waitsForHandover({ state: "waiting" })).toBe(true);
    expect(waitsForHandover({ state: "done", delivery: "queued" })).toBe(true);
    expect(waitsForHandover({ state: "refused" })).toBe(false);
  });
});
