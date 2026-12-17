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
