import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { recoveryText } from "./agentRowText";
import { type EndedChatController, type EndedChatOptions, createEndedChatView } from "./endedChatView";
import { t } from "./i18n";
import type { ConversationTranscriptAnswer } from "./ipc";
import { relativeTime } from "./relativeTime";

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

const NOW = Date.UTC(2026, 11, 16, 12);
const HOUR = 60 * 60 * 1_000;

const recorded: ConversationTranscriptAnswer = {
  outcome: "transcript",
  provider: "claude",
  conversation_id: "conversation-1",
  entries: [
    { role: "user", text: "Fix the menu" },
    { role: "agent", text: "The menu is fixed." },
  ],
  history_complete: true,
  cursor: {
    terminal_epoch: "terminal-1",
    conversation_id: "conversation-1",
    turn_completed_count: 0,
    turn_open: false,
    runtime_revision: 0,
  },
};

let controller: EndedChatController | undefined;

function open(overrides: Partial<EndedChatOptions> = {}) {
  const options = {
    fetch: vi.fn(async () => recorded),
    copyText: vi.fn(async () => true),
    activityAt: NOW - 22 * HOUR,
    now: () => NOW,
    ...overrides,
  };
  controller = createEndedChatView(options);
  const container = document.createElement("div");
  document.body.append(container);
  controller.mount(container);
  return { options, container };
}

const status = (container: HTMLElement) => container.querySelector<HTMLElement>(".chat__status");

beforeEach(() => document.body.replaceChildren());

afterEach(() => {
  controller?.dispose();
  controller = undefined;
});

describe("an ended agent's last conversation", () => {
  it.each([
    ["en", "Session ended. The conversation is safe.", "Resume session", "Reopening the session…", "That did not work — it is safe to try again."],
    ["ko", "세션이 끝났지만 대화는 안전해요.", "세션 재개", "세션을 다시 여는 중…", "이번엔 안 됐어요 — 다시 시도해도 안전해요."],
  ])("offers one resume at a time and a retry in %s", async (language, ended, resume, busy, failed) => {
    const locale = vi.spyOn(navigator, "language", "get").mockReturnValue(language);
    try {
      const start = vi.fn().mockRejectedValueOnce(new Error("private error"));
      const { container } = open({ resume: start });
      const line = container.querySelector(".chat__closed")!;
      const button = line.querySelector("button")!;
      expect(line.textContent).toBe(ended + resume);
      button.click();
      button.click();
      expect(button.disabled).toBe(true);
      expect(button.textContent).toBe(busy);
      expect(start).toHaveBeenCalledOnce();
      await flush();
      expect(line.textContent).toBe(failed + resume);
      expect(button.disabled).toBe(false);
      button.click();
      expect(start).toHaveBeenCalledTimes(2);
    } finally {
      locale.mockRestore();
    }
  });

  it.each([
    ["en", "This session can't be resumed from the phone. Check it on the computer."],
    ["ko", "이 세션은 휴대폰에서 재개할 수 없어요. 컴퓨터에서 확인하세요."],
  ])("removes the button after a final refusal in %s", async (language, refused) => {
    const locale = vi.spyOn(navigator, "language", "get").mockReturnValue(language);
    try {
      const { container } = open({ resume: async () => "refused" as const });
      const line = container.querySelector(".chat__closed")!;
      line.querySelector("button")!.click();
      await flush();
      expect(line.textContent).toBe(refused);
      expect(line.querySelector("button")).toBeNull();
    } finally {
      locale.mockRestore();
    }
  });

  it("reads the conversation once it is shown, and only once", async () => {
    const { options, container } = open();
    expect(options.fetch).not.toHaveBeenCalled();
    controller?.setVisible(true);
    expect(status(container)?.textContent).toBe(t("chat.loading"));
    await flush();
    expect(container.textContent).toContain("Fix the menu");
    expect(container.textContent).toContain("The menu is fixed.");
    expect(status(container)?.hidden).toBe(true);
    controller?.setVisible(false);
    controller?.setVisible(true);
    await flush();
    expect(options.fetch).toHaveBeenCalledTimes(1);
  });

  it("takes no message: the line where the composer stands says the session ended and when", async () => {
    const { container } = open();
    controller?.setVisible(true);
    await flush();
    expect(container.querySelector(".chat__composer")).toBeNull();
    expect(container.querySelector(".chat__input")).toBeNull();
    const closed = container.querySelector(".chat__closed");
    expect(closed?.textContent).toBe(`${t("chat.ended")}·${relativeTime(NOW - 22 * HOUR, NOW)}`);
    expect(closed?.children[1]?.getAttribute("aria-hidden")).toBe("true");
  });

  it("says only that the session ended when no time is known", () => {
    const { container } = open({ activityAt: undefined });
    expect(container.querySelector(".chat__closed")?.textContent).toBe(t("chat.ended"));
  });

  /** #3928: its computer put it to rest, so it didn't just end. */
  it("says that the agent rests, for how long, and where to wake it", () => {
    const { container } = open({ restingSinceMs: NOW - 50 * HOUR });
    expect(container.querySelector(".chat__closed")?.textContent).toBe(
      `${recoveryText({ restingSinceMs: NOW - 50 * HOUR }, NOW)}·${t("chat.restingWake")}`,
    );
  });

  it("says there is no record to show when the computer recorded none", async () => {
    const { container } = open({
      fetch: vi.fn(async (): Promise<ConversationTranscriptAnswer> => ({
        outcome: "refused",
        entries: [],
        history_complete: false,
        code: "conversation_unknown",
        detail: "none recorded",
      })),
    });
    controller?.setVisible(true);
    await flush();
    expect(status(container)?.textContent).toBe(t("chat.ended.none"));
    expect(status(container)?.querySelector("button")).toBeNull();
  });

  it("offers to read again when the computer could not answer, and keeps nothing it never read", async () => {
    const fetch = vi.fn<() => Promise<ConversationTranscriptAnswer>>()
      .mockRejectedValueOnce(new Error("relay closed"))
      .mockResolvedValueOnce(recorded);
    const { container } = open({ fetch });
    controller?.setVisible(true);
    await flush();
    expect(status(container)?.textContent).toBe(`${t("chat.ended.unread")}${t("chat.retry")}`);
    expect(container.querySelector(".chat__messages")?.childElementCount).toBe(0);
    status(container)?.querySelector("button")?.click();
    await flush();
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("The menu is fixed.");
    expect(status(container)?.hidden).toBe(true);
  });

  it("keeps the last message above a closing line that grew, unless the person scrolled back", async () => {
    let resized = () => {};
    vi.stubGlobal("ResizeObserver", class {
      constructor(private readonly changed: () => void) {}
      observe(target: Element) {
        if (target.classList.contains("chat__scroll")) resized = this.changed;
      }
      disconnect() {}
      unobserve() {}
    });
    try {
      const { container } = open({ resume: vi.fn(async () => "account_unavailable" as const) });
      controller?.setVisible(true);
      await flush();
      const scroll = container.querySelector<HTMLElement>(".chat__scroll")!;
      Object.defineProperties(scroll, { scrollHeight: { value: 900 }, clientHeight: { value: 400 } });
      scroll.scrollTop = 500;
      container.querySelector<HTMLButtonElement>(".chat__closed button")!.click();
      await flush();
      resized();
      expect(scroll.scrollTop).toBe(900);
      scroll.scrollTop = 100;
      scroll.dispatchEvent(new Event("scroll"));
      resized();
      expect(scroll.scrollTop).toBe(100);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("asks for the images its messages name by the conversation they are in", async () => {
    const readImage = vi.fn(async () => ({ outcome: "unavailable" as const }));
    const { container } = open({
      readImage,
      fetch: vi.fn(async () => ({
        ...recorded,
        entries: [
          {
            role: "user" as const,
            text: "[Image #1] Fix this",
            images: [{ record: 512, index: 0, media_type: "image/png", byte_size: 64, paste_id: 1 }],
          },
        ],
      })),
    });
    controller?.setVisible(true);
    await flush();
    await flush();
    expect(container.textContent).toContain("Fix this");
    expect(readImage).toHaveBeenCalledWith("conversation-1", expect.objectContaining({ record: 512, index: 0 }));
  });
});
