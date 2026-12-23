import { describe, expect, it } from "vitest";
import { endedRead } from "./endedChat";
import type { ConversationRefusal } from "./conversationRefusalWire";
import type { ConversationTranscriptAnswer } from "./ipc";

const transcript = (entries: ConversationTranscriptAnswer["entries"]): ConversationTranscriptAnswer => ({
  outcome: "transcript",
  provider: "codex",
  conversation_id: "conversation-9",
  entries,
  history_complete: true,
  cursor: {
    terminal_epoch: "terminal-1",
    conversation_id: "conversation-9",
    turn_completed_count: 0,
    turn_open: false,
    runtime_revision: 0,
  },
});

const refused = (code: ConversationRefusal): ConversationTranscriptAnswer => ({
  outcome: "refused",
  entries: [],
  history_complete: false,
  code,
  detail: "refused",
});

describe("an ended agent's last conversation", () => {
  it("shows the messages the computer recorded", () => {
    const read = endedRead(undefined, transcript([
      { role: "user", text: "Fix the menu" },
      { role: "agent", text: "The menu is fixed." },
    ]));
    expect(read.kind).toBe("shown");
    if (read.kind !== "shown") return;
    expect(read.changed).toBe(true);
    expect(read.transcript.conversationId).toBe("conversation-9");
    expect(read.transcript.entries.map((entry) => entry.text)).toEqual(["Fix the menu", "The menu is fixed."]);
    expect(endedRead(read.transcript, transcript([...read.transcript.entries]))).toMatchObject({ kind: "shown", changed: false });
  });

  it("has nothing to show where no conversation was recorded, its history is gone or it holds no message", () => {
    expect(endedRead(undefined, refused("conversation_unknown"))).toEqual({ kind: "none" });
    expect(endedRead(undefined, refused("transcript_unavailable"))).toEqual({ kind: "none" });
    expect(endedRead(undefined, transcript([]))).toEqual({ kind: "none" });
  });

  it("shows a conversation that holds only tool calls", () => {
    const read = endedRead(undefined, {
      ...transcript([]),
      tools: [{ after_entries: 0, id: "call-1", name: "Bash", state: "completed" }],
    } as ConversationTranscriptAnswer);
    expect(read.kind).toBe("shown");
  });

  it("says the computer no longer has a session it let go of", () => {
    expect(endedRead(undefined, refused("session_not_found"))).toEqual({ kind: "gone" });
  });

  it("could not read it now when the computer did not answer or refused another way", () => {
    for (const code of ["probe_timeout", "unavailable", "remote_unsupported", "unknown"] as const) {
      expect(endedRead(undefined, refused(code)), code).toEqual({ kind: "unread" });
    }
  });
});
