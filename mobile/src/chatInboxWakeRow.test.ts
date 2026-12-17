import { describe, expect, it, vi } from "vitest";
import { chatLines } from "./chat";
import { createChatImages } from "./chatImagesView";
import { chatLogRow } from "./chatLogRow";
import { isToolRun } from "./chatTools";
import type { InboxMessage } from "./conversationEntryWire";

const PROMPT = "Dure inbox message: 7c1e0a9b3d55\nThis wake stands for 5 unread messages.";

const message = (id: string): InboxMessage => ({ interaction_id: id, title: `Message ${id}`, text: "Details." });

describe("an inbox wake's row", () => {
  it("stays open when a later answer names more of the wake's messages", () => {
    const opened = new Set<string>();
    const options = { copyText: vi.fn(async () => true), images: createChatImages(), conversationId: "c", opened };
    const logRow = (told: InboxMessage[]) => {
      const [row] = chatLines({ entries: [{ role: "user", text: PROMPT, origin: { kind: "inbox_wake", messages: 5, told } }] });
      if (!row || isToolRun(row)) throw new Error("no row");
      return chatLogRow(row, options);
    };
    const first = logRow([message("a")]);
    const drawn = first.draw();
    if (!(drawn instanceof HTMLDetailsElement)) throw new Error("a row that opens");
    drawn.open = true;
    drawn.dispatchEvent(new Event("toggle"));

    const named = logRow([message("a"), message("b")]);
    expect(named.key).not.toBe(first.key);
    const redrawn = named.draw();
    expect(redrawn instanceof HTMLDetailsElement && redrawn.open).toBe(true);
    expect(redrawn.querySelectorAll(".chat__inbox-list > .chat__summary")).toHaveLength(2);
  });
});
