import { describe, expect, it } from "vitest";
import { messagesWithReceipts, unansweredByAgent, unansweredText } from "../cli/lib/personal-receipts.mjs";

describe("personal message receipts", () => {
  it.each([{ receipts: undefined }, { receipts: [{ seq: 1, status: "newer-state" }, { seq: 9, status: "answered" }] }])("renders old and newer pages: %j", async ({ receipts }) => {
    const page = { messages: [{ seq: 1, author: "person", body: "My question" }], more: false, ...(receipts ? { receipts } : {}) };
    expect(messagesWithReceipts(page)).toHaveLength(1);
    const result = await unansweredByAgent(async query => ({ done: query.read === "recent"
      ? { items: [{ conversation: "c", with: [{ principal: "agent", kind: "agent", agentId: "a", name: "Worker" }] }] }
      : page }));
    expect(result.complete).toBe(true);
    expect(unansweredText(result)).toContain("1  Sent  My question");
  });

  it("leaves a later queued message unanswered after one reply covers a stretch", async () => {
    const result = await unansweredByAgent(async query => ({ done: query.read === "recent"
      ? { items: [{ conversation: "c", with: [{ principal: "agent", kind: "agent", agentId: "a" }] }] }
      : { more: false, messages: [1, 2, 3].map(seq => ({ seq, author: "person", body: `Part ${seq}` })),
        receipts: [{ seq: 1, status: "answered" }, { seq: 2, status: "answered" }, { seq: 3, status: "sent" }] } }));
    expect(result.agents[0].messages.map(message => message.seq)).toEqual([3]);
  });

  it("reports when its bounded reads leave messages unexamined", async () => {
    const result = await unansweredByAgent(async () => ({ done: { items: [], next: { conversation: "c", atMs: 1 } } }), 1);
    expect(result.complete).toBe(false);
    expect(unansweredText(result)).toContain("not read");
  });
});
