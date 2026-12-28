import { describe, expect, it } from "vitest";
import { chatItemNotice } from "./agentChatItemNotice";

const remote = { profile_id: "build-box", agent_id: "agent-remote-1", name: "claude-3" };

describe("Dure's notice beside a chat message", () => {
  it("reads a child's results and who a remote message is from", () => {
    expect(
      chatItemNotice({
        kind: "child_results",
        parts: [
          { name: "work-5", outcome: "error" },
          { name: "work-6", outcome: "turn_completed" },
        ],
      }),
    ).toEqual({
      kind: "child_results",
      parts: [
        { name: "work-5", outcome: "error" },
        { name: "work-6", outcome: "turn_completed" },
      ],
    });
    expect(chatItemNotice({ kind: "remote_message", sender: { label: "an agent on build-box", remote } })).toEqual({
      kind: "remote_message",
      sender: {
        label: "an agent on build-box",
        remote: { profileId: "build-box", agentId: "agent-remote-1", name: "claude-3" },
      },
    });
    // A relayed sender, on the backend it is delivered on: a label alone.
    expect(
      chatItemNotice({ kind: "remote_message", sender: { label: "an agent on gpu-box, via a linked computer" } }),
    ).toEqual({ kind: "remote_message", sender: { label: "an agent on gpu-box, via a linked computer" } });
  });

  it("takes a notice of a kind or shape it doesn't know as none, so the message shows as it did", () => {
    for (const notice of [
      undefined,
      null,
      "child_results",
      { kind: "poll_results", votes: 3 },
      { kind: "child_results", parts: [] },
      { kind: "child_results", parts: [{ name: "work-5", outcome: "vanished" }] },
      { kind: "child_results", parts: [{ name: "work-5", outcome: "error", agent: "x" }] },
      { kind: "child_results", parts: [{ name: "work-5", outcome: "error" }], extra: 1 },
      { kind: "remote_message" },
      { kind: "remote_message", sender: { label: "x", remote: { ...remote, host: "gpu-box" } } },
      { kind: "remote_message", sender: { label: "x", remote }, extra: 1 },
    ]) {
      expect(chatItemNotice(notice)).toBeUndefined();
    }
  });

  it("reads a move to another account by why it stopped, and a kind it doesn't know by its summary", () => {
    const summary = "Moved to another account after a usage limit. The agent continues.";
    expect(chatItemNotice({ kind: "account_move", stopped_by: "usage_limit", summary })).toEqual({
      kind: "account_move",
      stoppedBy: "usage_limit",
    });
    // A reason the phone doesn't know reads as the move without one.
    expect(chatItemNotice({ kind: "account_move", stopped_by: "a_later_reason", summary })).toEqual({
      kind: "account_move",
    });
    for (const notice of [
      { kind: "other", summary: "A poll closed." },
      { kind: "poll_results", votes: 3, summary: "A poll closed." },
      { kind: "account_move", stopped_by: "usage_limit", extra: 1, summary: "A poll closed." },
    ]) {
      expect(chatItemNotice(notice)).toEqual({ kind: "other", summary: "A poll closed." });
    }
    for (const summary of ["", "Two\nlines.", "x".repeat(513)]) {
      expect(chatItemNotice({ kind: "poll_results", summary })).toBeUndefined();
    }
  });

  it("reads the destination and optional reason of a provider move", () => {
    const move = { kind: "provider_move", provider: "codex" };
    const summary = "Moved to Codex. The agent continues.";
    for (const stoppedBy of ["usage_limit", "authentication_failed"]) {
      expect(chatItemNotice({ ...move, stopped_by: stoppedBy, summary })).toEqual({ ...move, stoppedBy });
    }
    expect(chatItemNotice({ ...move, summary })).toEqual(move);
    expect(chatItemNotice({ ...move, stopped_by: "a_later_reason", summary })).toEqual(move);
  });

  it("keeps the summary of older or unreadable provider moves without guessing a provider", () => {
    const summary = "Moved to Codex. The agent continues.";
    const move = { kind: "provider_move", summary };
    const fallback = { kind: "other", summary };
    expect(chatItemNotice(fallback)).toEqual(fallback);
    expect(chatItemNotice(move)).toEqual(fallback);
    for (const provider of ["", " ", " codex", "unknown", "constructor", null, 1, ["codex"]]) {
      expect(chatItemNotice({ ...move, provider })).toEqual(fallback);
    }
    expect(chatItemNotice({ ...move, provider: "codex", stopped_by: 7 })).toEqual(fallback);
    expect(chatItemNotice({ ...move, provider: "codex", extra: true })).toEqual(fallback);
    expect(chatItemNotice({ ...move, provider: "unknown", summary: "" })).toBeUndefined();
  });

  it("bounds a sender as the app does: nonempty, at most 256 bytes", () => {
    const sender = (fields: Record<string, unknown>) =>
      chatItemNotice({ kind: "remote_message", sender: { label: "an agent on build-box", remote: { ...remote, ...fields } } });
    const wide = "가".repeat(85); // 255 bytes
    expect(sender({ name: wide })).toBeDefined();
    expect(sender({ name: `${wide}a` })).toBeDefined();
    expect(sender({ name: `${wide}가` })).toBeUndefined();
    for (const field of ["profile_id", "agent_id", "name"]) expect(sender({ [field]: "" })).toBeUndefined();
    expect(sender({ name: undefined })).toBeDefined();
    expect(sender({ agent_id: undefined })).toBeUndefined();
    expect(chatItemNotice({ kind: "remote_message", sender: { label: "" } })).toBeUndefined();
    expect(chatItemNotice({ kind: "remote_message", sender: { label: "a".repeat(257) } })).toBeUndefined();
    expect(
      chatItemNotice({ kind: "child_results", parts: [{ name: "a".repeat(257), outcome: "error" }] }),
    ).toBeUndefined();
  });
});
