import { describe, expect, it } from "vitest";
import { readConversationSummary, summarizedPrompt } from "../cli/lib/contracts/conversation-summary.mjs";

// The rule the desktop chat, dure transcript and the phone's chat read.
const user = (clientMessageId, markdown) => ({ clientMessageId, body: { type: "message", role: "user", markdown } });
const summary = (clientMessageId, value) => ({
  clientMessageId,
  body: readConversationSummary({
    type: "provider_evidence",
    namespace: "provider.claude",
    kind: "conversation_summary",
    value,
  }),
});
const standing = (items) => {
  const stands = summarizedPrompt(items.map((item) => ({ item })));
  return items.filter(stands).map((item) => item.body.markdown);
};

describe("prompts a compaction's summary stands for", () => {
  it("is the message of its id that is its command, written with spaces around it", () => {
    expect(
      standing([
        user("prompt-1", "Fix the menu"),
        user("prompt-1", "  /compact keep the tests\n"),
        summary("prompt-1", { markdown: "Summary", trigger: "manual", command: "/compact keep the tests" }),
        user("prompt-2", "/compact keep the tests"),
      ]),
    ).toEqual(["  /compact keep the tests\n"]);
  });

  it("is nothing for an automatic summary, one without an id, or evidence that doesn't read", () => {
    expect(
      standing([
        user("prompt-1", "/compact"),
        summary("prompt-1", { markdown: "Summary", trigger: "auto" }),
        summary(null, { markdown: "Summary", command: "/compact" }),
        summary("prompt-1", { markdown: "Summary", command: "/compact", extra: true }),
        summary("prompt-1", { markdown: "Summary", command: null }),
      ]),
    ).toEqual([]);
  });

  it("trims Unicode White_Space as Rust does: a byte order mark stays, a next-line character goes", () => {
    expect(
      standing([
        user("prompt-1", "﻿/compact"),
        summary("prompt-1", { markdown: "Summary", command: "/compact" }),
        user("prompt-2", "\u0085/compact\u0085"),
        summary("prompt-2", { markdown: "Summary", command: "/compact" }),
      ]),
    ).toEqual(["\u0085/compact\u0085"]);
  });

  it("reads a message with a long run of spaces in a single pass", () => {
    const long = `see the log:${" ".repeat(200_000)}end`;
    expect(standing([user("prompt-1", long), summary("prompt-1", { markdown: "Summary", command: "/compact" })])).toEqual(
      [],
    );
  });
});
