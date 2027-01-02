import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { CHAT_TRANSCRIPT_LIMIT, SILENT_CLOSES_BEFORE_UPDATE } from "./chat";
import { IMAGE_RETRY_DELAYS_MS } from "./chatImages";
import { CHAT_QUEUE_STORAGE_KEY, loadChatEntry, queueKey, saveReturnedDraft } from "./chatQueue";
import { type ChatController, type ChatViewOptions, createChatView } from "./chatView";
import { t } from "./i18n";
import { agentBox, keptDraft, putBack } from "./personalKept";
import type { PromptPicture } from "./promptPictures";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import workMessages from "../../crates/dure-app/testdata/work-message-v1.json";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { relativeTime } from "./relativeTime";
import type { ConversationImage, InboxMessage } from "./conversationEntryWire";
import type {
  ConversationImageAnswer,
  ConversationTranscriptAnswer,
  HubProbeSession,
  WatchNotice,
} from "./ipc";
import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { FollowNotice } from "./watchCommands";

/**
 * A session per test: deliveries in flight are held per session for as long
 * as the module lives, so a held one must not reach the next test.
 */
let key = "";
let sessions = 0;

function runtime(overrides: Partial<AgentRuntimeState> = {}): AgentRuntimeState {
  return {
    lifecycle: "running",
    activity: "waiting",
    attention: "none",
    revision: "1",
    turnCompletedCount: "1",
    ...overrides,
  };
}

const CURSOR = {
  terminal_epoch: "terminal-2",
  conversation_id: "conversation-1",
  turn_completed_count: 1,
  turn_open: false,
  runtime_revision: 1,
};

const TRANSCRIPT: ConversationTranscriptAnswer = {
  outcome: "transcript",
  provider: "claude",
  conversation_id: "conversation-1",
  entries: [
    { role: "user", text: "Run the tests" },
    { role: "agent", text: "Done:\n\n```\nok 12\n```" },
  ],
  history_complete: true,
  cursor: CURSOR,
};

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const MINUTE = 60_000;

/** A send whose answer the test gives when it chooses. */
function heldSend() {
  const answers: ((answer: AgentPromptAnswer) => void)[] = [];
  const send = vi.fn<ChatViewOptions["send"]>(
    () =>
      new Promise<AgentPromptAnswer>((resolve) => {
        answers.push(resolve);
      }),
  );
  return { send, answer: (value: AgentPromptAnswer) => answers.shift()?.(value) };
}

let controller: ChatController | undefined;

function open(overrides: Partial<ChatViewOptions> = {}) {
  const options = {
    queueKey: key,
    terminalEpoch: "terminal-1",
    fetch: vi.fn(async () => TRANSCRIPT),
    send: vi.fn(
      async (): Promise<AgentPromptAnswer> => ({ state: "written_to_pty", record_id: "r-1" }),
    ),
    copyText: vi.fn(async () => true),
    openTerminal: vi.fn(),
    fallBack: vi.fn(),
    storage: localStorage,
    pollIntervalMs: 60_000,
    ...overrides,
  };
  controller = createChatView(options);
  const container = document.createElement("div");
  document.body.append(container);
  controller.mount(container);
  return { options, controller, container };
}

/** Leave the session: the screen goes, and its controller with it. */
function leave(opened: { container: HTMLElement }): void {
  controller?.dispose();
  controller = undefined;
  opened.container.remove();
}

function composer(container: HTMLElement): HTMLTextAreaElement {
  const input = container.querySelector<HTMLTextAreaElement>(".chat__input");
  if (!input) throw new Error("no composer");
  return input;
}

function type(container: HTMLElement, text: string): void {
  const input = composer(container);
  input.value = text;
  input.dispatchEvent(new Event("input"));
  container.querySelector<HTMLButtonElement>(".chat__send")?.click();
}

beforeEach(() => {
  localStorage.clear();
  document.body.replaceChildren();
  sessions += 1;
  key = queueKey("hub-1", "box-1", "workspace-1", `session-${sessions}`);
});

afterEach(() => {
  controller?.dispose();
  controller = undefined;
  vi.useRealTimers();
});

describe("images in the person's messages", () => {
  const pasted = (index: number, overrides: Partial<ConversationImage> = {}): ConversationImage => ({
    record: 4_096,
    index,
    media_type: "image/png",
    byte_size: 2_048,
    width: 960,
    height: 540,
    paste_id: index + 1,
    ...overrides,
  });
  const withImages = (text: string, images: ConversationImage[]): ConversationTranscriptAnswer => ({
    ...TRANSCRIPT,
    entries: [{ role: "user", text, images }, TRANSCRIPT.entries[1]],
  });
  const PNG: ConversationImageAnswer = { outcome: "image", media_type: "image/png", data_b64: "iVBORw0KGgo=" };

  async function shown(answer: ConversationTranscriptAnswer, readImage: ChatViewOptions["readImage"]) {
    const opened = open({ fetch: vi.fn(async () => answer), readImage });
    controller?.setVisible(true);
    await flush();
    await flush();
    const bubble = opened.container.querySelector<HTMLElement>(".chat__row--user .chat__bubble");
    if (!bubble) throw new Error("no person's bubble");
    return { ...opened, bubble };
  }

  it("draws thumbnails above the words in place of their tokens, each in its final box", async () => {
    const readImage = vi.fn(async () => PNG);
    const { bubble } = await shown(withImages("[Image #1] [Image #2] which is right?", [pasted(0), pasted(1)]), readImage);
    expect(bubble.querySelector(".chat__p")?.textContent).toBe("which is right?");
    const thumbs = bubble.querySelectorAll<HTMLButtonElement>(".chat__image");
    expect(thumbs).toHaveLength(2);
    // The phone's row: one 6rem height, the width the aspect makes it.
    expect([thumbs[0].style.width, thumbs[0].style.height]).toEqual(["171px", "96px"]);
    expect(thumbs[0].querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    expect(readImage).toHaveBeenCalledWith("conversation-1", pasted(0));
    expect(readImage).toHaveBeenCalledWith("conversation-1", pasted(1));
    expect(bubble.firstElementChild?.classList.contains("chat__images")).toBe(true);
  });

  it("keeps an image it cannot show in its place as its chip, never a broken picture", async () => {
    const readImage = vi.fn(async (_: string, image: ConversationImage) =>
      image.index === 0 ? PNG : ({ outcome: "unavailable" } as const),
    );
    const { bubble } = await shown(
      withImages("[Image #1] [Image #2] [Image #3] compare", [
        pasted(0),
        pasted(1),
        pasted(2, { byte_size: 0 }),
      ]),
      readImage,
    );
    // The row keeps every place: the one shown, then the two chips, in order.
    const places = [...bubble.querySelectorAll<HTMLElement>(".chat__images-row > *")];
    expect(places.map((place) => place.className)).toEqual(["chat__image", "chat__file", "chat__file"]);
    expect(places.slice(1).map((chip) => chip.textContent)).toEqual([
      t("chat.image.pasted", { number: 2 }),
      t("chat.image.pasted", { number: 3 }),
    ]);
    expect(places[1]?.title).toBe(t("chat.image.unavailable"));
    // An image held elsewhere is not asked for.
    expect(readImage).toHaveBeenCalledTimes(2);
  });

  it("shows the pictures a message attached as files, read when asked, and the other files by name", async () => {
    const text = buildPromptWithAttachments("which chart?", [
      "/home/a/.dure/chat-attachments/native-1/0-before.png",
      "/home/a/.dure/chat-attachments/native-1/1-build.log",
      "/home/a/.dure/chat-attachments/native-1/2-after.png",
    ]);
    const readImage = vi.fn(async () => PNG);
    const answer: ConversationTranscriptAnswer = {
      ...TRANSCRIPT,
      entries: [
        {
          role: "user",
          text,
          // The pictures' lines come first: the computer names them by those places.
          attachments: [
            { record: 8_192, index: 0 },
            { record: 8_192, index: 1 },
          ],
        },
        TRANSCRIPT.entries[1],
      ],
    };
    const { bubble } = await shown(answer, readImage);
    const thumbs = bubble.querySelectorAll<HTMLButtonElement>(".chat__image");
    expect(thumbs).toHaveLength(2);
    // Each by its own name, in the viewer too.
    expect(thumbs[1].querySelector("img")?.alt).toBe("after.png");
    expect(readImage).toHaveBeenCalledWith("conversation-1", {
      record: 8_192,
      index: 0,
      attached: true,
      label: "before.png",
    });
    expect(readImage).toHaveBeenCalledWith("conversation-1", {
      record: 8_192,
      index: 1,
      attached: true,
      label: "after.png",
    });
    expect([...bubble.querySelectorAll(".chat__files li")].map((item) => item.textContent)).toEqual(["build.log"]);
    expect(bubble.querySelector(".chat__p")?.textContent).toBe("which chart?");
  });

  it("shows a message of only images without the bubble's fill", async () => {
    const { bubble } = await shown(withImages("[Image #1]", [pasted(0)]), vi.fn(async () => PNG));
    expect(bubble.classList.contains("chat__bubble--pictures")).toBe(true);
    expect(bubble.querySelector(".chat__p")).toBeNull();
  });

  it("opens a thumbnail in the viewer and gives focus back when it closes", async () => {
    const { bubble } = await shown(withImages("[Image #1] look", [pasted(0)]), vi.fn(async () => PNG));
    const thumb = bubble.querySelector<HTMLButtonElement>(".chat__image");
    thumb?.focus();
    thumb?.click();
    const viewer = document.querySelector<HTMLElement>(".image-viewer");
    expect(viewer?.getAttribute("role")).toBe("dialog");
    expect(viewer?.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    expect(viewer?.getAttribute("aria-label")).toBe(t("chat.image.pasted", { number: 1 }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(document.querySelector(".image-viewer")).toBeNull();
    expect(document.activeElement).toBe(thumb);
  });

  it("reads an image once across repaints, and closes its viewer with the chat", async () => {
    const readImage = vi.fn(async () => PNG);
    const first = withImages("[Image #1] look", [pasted(0)]);
    const answers = [first, { ...first, entries: [...first.entries, { role: "user" as const, text: "and?" }] }];
    const opened = open({ fetch: vi.fn(async () => answers.shift() ?? first), readImage });
    controller?.setVisible(true);
    await flush();
    await flush();
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    controller?.observe(runtime({ turnCompletedCount: "3" }));
    await flush();
    await flush();
    expect(opened.container.querySelectorAll(".chat__row--user")).toHaveLength(2);
    expect(readImage).toHaveBeenCalledTimes(1);
    opened.container.querySelector<HTMLButtonElement>(".chat__image")?.click();
    expect(document.querySelector(".image-viewer")).not.toBeNull();
    leave(opened);
    expect(document.querySelector(".image-viewer")).toBeNull();
  });

  it("keeps loading a kept message's image while the agent's next message arrives", async () => {
    let answer: (value: ConversationImageAnswer) => void = () => {};
    const readImage = vi.fn(() => new Promise<ConversationImageAnswer>((resolve) => (answer = resolve)));
    const first = withImages("[Image #1] look", [pasted(0)]);
    const answers = [first, { ...first, entries: [...first.entries, { role: "agent" as const, text: "Looking" }] }];
    const opened = open({ fetch: vi.fn(async () => answers.shift() ?? first), readImage });
    controller?.setVisible(true);
    await flush();
    await flush();
    const row = opened.container.querySelector(".chat__row--user");
    expect(readImage).toHaveBeenCalledTimes(1);
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    await flush();
    expect(opened.container.querySelectorAll(".chat__row")).toHaveLength(2);
    expect(opened.container.querySelector(".chat__row--user")).toBe(row);
    answer(PNG);
    await flush();
    expect(row?.querySelector(".chat__image img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    expect(readImage).toHaveBeenCalledTimes(1);
  });

  it("keeps the box and asks again when an ask gets no answer, then offers a tap", async () => {
    vi.useFakeTimers();
    try {
      const readImage = vi.fn(async (): Promise<ConversationImageAnswer> => ({
        outcome: "refused",
        code: "probe_timeout",
      }));
      const opened = open({ fetch: vi.fn(async () => withImages("[Image #1] look", [pasted(0)])), readImage });
      controller?.setVisible(true);
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(0);
      const thumb = () => opened.container.querySelector<HTMLButtonElement>(".chat__image");
      // No answer is not "unavailable": the box stays, not a chip.
      expect(thumb()?.getAttribute("aria-busy")).toBe("true");
      expect(opened.container.querySelector(".chat__images-row > .chat__file")).toBeNull();
      expect(readImage).toHaveBeenCalledTimes(1);
      for (const delay of IMAGE_RETRY_DELAYS_MS) await vi.advanceTimersByTimeAsync(delay);
      expect(readImage).toHaveBeenCalledTimes(1 + IMAGE_RETRY_DELAYS_MS.length);
      expect(thumb()?.classList.contains("chat__image--retry")).toBe(true);
      expect(thumb()?.getAttribute("aria-label")).toBe(
        t("chat.image.retry", { name: t("chat.image.pasted", { number: 1 }) }),
      );

      readImage.mockResolvedValueOnce(PNG);
      thumb()?.click();
      await vi.advanceTimersByTimeAsync(0);
      expect(thumb()?.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives the platform's Back to an open viewer, and takes it back when it closes", async () => {
    const releases: Array<ReturnType<typeof vi.fn>> = [];
    const backs: Array<() => void> = [];
    const holdBack = vi.fn((close: () => void) => {
      backs.push(close);
      const release = vi.fn();
      releases.push(release);
      return release;
    });
    const opened = open({
      fetch: vi.fn(async () => withImages("[Image #1] look", [pasted(0)])),
      readImage: vi.fn(async () => PNG),
      holdBack,
    });
    controller?.setVisible(true);
    await flush();
    await flush();
    opened.container.querySelector<HTMLButtonElement>(".chat__image")?.click();
    expect(holdBack).toHaveBeenCalledOnce();
    backs[0]?.();
    expect(document.querySelector(".image-viewer")).toBeNull();
    expect(releases[0]).toHaveBeenCalledOnce();
  });

  it("keeps every token of a server's message, which names no images", async () => {
    const { bubble } = await shown(
      { ...TRANSCRIPT, entries: [{ role: "user", text: "[Image #1] look" }, TRANSCRIPT.entries[1]] },
      undefined,
    );
    expect(bubble.textContent).toBe("[Image #1] look");
    expect(bubble.querySelector(".chat__images")).toBeNull();
  });
});

describe("the chat view", () => {
  it("keeps the agent's quote separate in an older Work reply from the transcript", async () => {
    const reply = workMessages.messages.find((message) => message.case === "a reply, whose quoted message is not the person's words now");
    if (!reply) throw new Error("Missing Work reply");
    const { container } = open({
      fetch: async () => ({
        ...TRANSCRIPT,
        entries: [{ role: "user", text: reply.prompt }],
      }),
    });
    controller?.setVisible(true);
    await flush();
    const bubble = container.querySelector(".chat__row--user .chat__bubble");
    expect(bubble?.querySelector("blockquote.chat__quote + .chat__p")?.textContent).toBe("Yes.");
    expect(bubble?.firstElementChild?.textContent).toBe("The release can go out tomorrow");
    expect(bubble?.textContent).not.toContain("personal workspace");
  });

  it("shows the conversation as messages once visible, agent text as markdown", async () => {
    const { options, container } = open();
    controller?.setVisible(true);
    await flush();
    expect(options.fetch).toHaveBeenCalledWith(undefined);
    const rows = container.querySelectorAll(".chat__row");
    expect(rows).toHaveLength(2);
    expect(rows[0].classList.contains("chat__row--user")).toBe(true);
    expect(rows[1].querySelector("pre.chat__code")?.textContent).toBe("ok 12");
  });

  it("shows the messages only from a computer that sends no tool calls", async () => {
    const { container } = open();
    controller?.setVisible(true);
    await flush();
    expect(container.querySelectorAll(".chat__row")).toHaveLength(2);
    expect(container.querySelector(".chat__tools")).toBeNull();
  });

  it("draws a compaction as the folded summary row, the typed command inside it", async () => {
    const { container } = open({
      fetch: vi.fn(async () => ({
        ...TRANSCRIPT,
        entries: [
          { role: "user" as const, text: "Run the tests" },
          { role: "user" as const, text: "", summary: { text: "Kept going", automatic: true } },
          { role: "user" as const, text: "/compact keep the tests", summary: { text: "**Request**\n- Fix the menu" } },
        ],
      })),
    });
    controller?.setVisible(true);
    await flush();
    expect(container.querySelectorAll(".chat__row")).toHaveLength(1);
    const [automatic, typed] = container.querySelectorAll<HTMLDetailsElement>("details.chat__summary");
    expect(automatic?.querySelector("summary")?.textContent?.trim()).toBe(t("chat.summary.automatic"));
    expect(typed?.querySelector("summary")?.textContent).toContain(t("chat.summary.typed"));
    expect(typed?.querySelector(".chat__summary-command")?.textContent).toBe("/compact keep the tests");
    expect(typed?.querySelector("strong")?.textContent).toBe("Request");
  });

  it("draws Dure's inbox wake as one quiet row with who sent it and its title, never the person's bubble", async () => {
    const prompt = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";
    const wake = (messages: number, told?: InboxMessage[]) => ({
      role: "user" as const,
      text: prompt,
      origin: { kind: "inbox_wake" as const, messages, ...(told ? { told } : {}) },
    });
    const { container } = open({
      fetch: vi.fn(async () => ({
        ...TRANSCRIPT,
        entries: [
          { role: "user" as const, text: "Run the tests" },
          wake(1, [
            {
              interaction_id: "m1",
              agent_id: "agent-lead",
              agent_name: "lead",
              title: "[dure send · from lead]",
              text: "## #1573 is merged\n\nThe **checks** are green.",
            },
          ]),
          wake(5, [
            { interaction_id: "m2", label: "nightly", title: "Build failed", text: "Step 3.", truncated: true },
            { interaction_id: "m3", title: "Done", text: "" },
          ]),
          wake(1),
        ],
      })),
    });
    controller?.setVisible(true);
    await flush();
    expect(container.querySelectorAll(".chat__row")).toHaveLength(1);
    expect(container.textContent).not.toContain("02cd4ff143f1");
    const line = (row: Element | null | undefined) => row?.querySelector(".chat__summary-words")?.textContent?.trim();
    // A separator keeps to the end of its line.
    const joined = (...parts: string[]) => parts.join("\u00a0· ");
    const [one, digest, failed] = container.querySelectorAll<HTMLDetailsElement>("details.chat__summary");
    const from = (sender: string) => t("chat.inbox.from", { sender });
    expect(line(one)).toBe(joined(t("chat.inbox.label"), from("lead"), "#1573 is merged"));
    expect(one?.querySelector(".chat__summary-text")?.textContent).toBe("The checks are green.");
    expect(line(digest)).toBe(joined(t("chat.inbox.label"), t("chat.inbox.messages", { n: 5 })));
    expect(line(failed)).toBe(joined(from(t("agentChat.notice.labelSender", { label: "nightly" })), "Build failed"));
    expect(failed?.querySelector(".chat__truncated")?.textContent).toBe(t("chat.inbox.truncated"));
    const list = digest?.querySelector(".chat__inbox-list");
    expect([...(list?.children ?? [])].map((row) => row.querySelector(".chat__summary-words")?.textContent?.trim() ?? row.textContent)).toEqual([
      line(failed),
      "Done",
      t("chat.inbox.more.other", { n: 3 }),
    ]);
    const lines = container.querySelectorAll("p.chat__summary");
    expect(line(lines[lines.length - 1])).toBe(t("chat.inbox.message"));
  });

  it("gives each code block in the agent's answer a copy button, and inline code none", async () => {
    const { options, container } = open({
      fetch: vi.fn(async () => ({
        ...TRANSCRIPT,
        entries: [
          { role: "user" as const, text: "```\nnot markdown\n```" },
          { role: "agent" as const, text: "Run `pnpm test` or:\n\n```sh\npnpm test --run\n```\n\n```\nok 12\nok 13\n```" },
        ],
      })),
    });
    controller?.setVisible(true);
    await flush();
    const [user, agent] = container.querySelectorAll(".chat__row");
    expect(user.querySelector(".chat__code-copy")).toBeNull();
    expect(agent.querySelector(".chat__inline-code")?.closest(".chat__code-block")).toBeNull();
    const buttons = agent.querySelectorAll<HTMLButtonElement>(".chat__code-copy");
    expect(buttons).toHaveLength(2);
    buttons[1].click();
    buttons[0].click();
    expect(vi.mocked(options.copyText).mock.calls).toEqual([["ok 12\nok 13"], ["pnpm test --run"]]);
  });

  it("asks again with the cursor when a turn completes, not on progress", async () => {
    const { options } = open();
    controller?.observe(runtime());
    controller?.setVisible(true);
    await flush();
    controller?.observe(runtime({ revision: "2" }));
    await flush();
    expect(options.fetch).toHaveBeenCalledTimes(1);
    controller?.observe(runtime({ revision: "3", turnCompletedCount: "2" }));
    await flush();
    expect(options.fetch).toHaveBeenCalledTimes(2);
    expect(options.fetch).toHaveBeenLastCalledWith(TRANSCRIPT.cursor);
  });

  it("restores an unconfirmed alert reply only into a visible terminal box and keeps it across agents", async () => {
    putBack(localStorage, "computer", agentBox("one"), { text: "Next", uncertain: true });
    const first = open({ replyKey: { hubId: "computer", agentId: "one" } });
    expect(composer(first.container).value).toBe("");
    first.controller.setVisible(true);
    await flush();
    expect(composer(first.container).value).toBe("Next");
    expect(first.container.textContent).toContain(t("chat.returned.uncertain"));
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "returned", text: "Next", reason: "uncertain" });
    expect(keptDraft(localStorage, "computer", agentBox("one"))).toBeUndefined();
    leave(first);
    const other = open({ queueKey: "another-agent" });
    expect(composer(other.container).value).toBe("");
    leave(other);
    expect(composer(open().container).value).toBe("Next");
  });

  it("keeps the unconfirmed pictures-lost warning when an alert reply joins the prompt", async () => {
    saveReturnedDraft(localStorage, key, "Earlier", "uncertain_pictures_lost");
    const view = open({ replyKey: { hubId: "computer", agentId: "one" } });
    view.controller.setVisible(true);
    await flush();
    putBack(localStorage, "computer", agentBox("one"), { text: "Next", clientId: "press" });
    view.controller.restoreReply();
    expect(composer(view.container).value).toBe("Next\n\nEarlier");
    expect(view.container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.uncertainPicturesLost"));
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "returned", reason: "uncertain_pictures_lost" });
  });

  it.each([false, true])("keeps one copy of a terminal press across edits and reopening (queued: %s)", async (queued) => {
    const replyKey = { hubId: "computer", agentId: "one" };
    const deliver = () => putBack(localStorage, "computer", agentBox("one"), { text: "Next", clientId: "press", uncertain: true });
    const show = async () => {
      const view = open({ replyKey });
      view.controller.observe(runtime({ activity: "working" }));
      view.controller.setVisible(true);
      await flush();
      return view;
    };
    const first = await show();
    if (queued) type(first.container, "Waiting");
    deliver();
    deliver();
    first.controller.restoreReply();
    const input = composer(first.container);
    expect(input.value).toBe("Next");
    input.value += " edited";
    input.dispatchEvent(new Event("input"));
    leave(first);
    deliver();
    const second = await show();
    expect(composer(second.container).value).toBe("Next edited");
    second.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    expect(loadChatEntry(localStorage, key)).toMatchObject({
      kind: "queued", prompt: { text: queued ? "Waiting\n\nNext edited" : "Next edited" },
    });
    second.controller.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(second.options.send).toHaveBeenCalledExactlyOnceWith(queued ? "Waiting\n\nNext edited" : "Next edited", {
      terminalEpoch: "terminal-2",
      conversationId: "conversation-1",
    }, []);
  });

  it("keeps a returned alert until the terminal queue is free", async () => {
    const view = open({ replyKey: { hubId: "computer", agentId: "one" } });
    view.controller.observe(runtime({ activity: "working" }));
    view.controller.setVisible(true);
    await flush();
    type(view.container, "Waiting");
    putBack(localStorage, "computer", agentBox("one"), { text: "Next" });
    view.controller.restoreReply();
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "queued", prompt: { text: "Waiting" } });
    expect(keptDraft(localStorage, "computer", agentBox("one"))?.replies).toHaveLength(1);
    expect(composer(view.container).value).toBe("Next");
    view.controller.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(view.options.send).toHaveBeenCalledTimes(1);
    expect(composer(view.container).value).toBe("Next");
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "returned", text: "Next" });
  });

  it("edits a returned reply above a waiting prompt without replacing the prompt or later restoring twice", async () => {
    const replyKey = { hubId: "computer", agentId: "one" };
    const first = open({ replyKey });
    first.controller.observe(runtime({ activity: "working" }));
    first.controller.setVisible(true);
    await flush();
    type(first.container, "Waiting");
    putBack(localStorage, "computer", agentBox("one"), { text: "Next", uncertain: true });
    first.controller.restoreReply();
    const input = composer(first.container);
    input.value += " amended";
    input.dispatchEvent(new Event("input"));
    leave(first);
    const second = open({ replyKey });
    second.controller.observe(runtime({ activity: "working" }));
    second.controller.setVisible(true);
    await flush();
    expect(composer(second.container).value).toBe("Next amended");
    expect(second.container.textContent).toContain(t("chat.returned.uncertain"));
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "queued", prompt: { text: "Waiting" } });
    second.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "queued", prompt: { text: "Waiting\n\nNext amended" } });
    expect(keptDraft(localStorage, "computer", agentBox("one"))).toBeUndefined();
  });

  it("keeps the composer enabled while the agent works and queues the prompt", async () => {
    const { options, container } = open();
    controller?.observe(runtime({ activity: "working" }));
    controller?.setVisible(true);
    await flush();
    expect(composer(container).disabled).toBe(false);

    type(container, "Now lint");
    await flush();
    expect(options.send).not.toHaveBeenCalled();
    expect(container.querySelector(".chat__row--queued")?.textContent).toContain("Now lint");
    expect(container.querySelector(".chat__row--queued")?.textContent).toContain(
      t("chat.queue.queued"),
    );
    // Persisted for the session, so it outlives the app.
    expect(loadChatEntry(localStorage, key)).toMatchObject({
      kind: "queued",
      prompt: { text: "Now lint" },
    });

    // Idle with no attention: delivered, fenced on what the person was reading.
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(options.send).toHaveBeenCalledWith("Now lint", {
      terminalEpoch: "terminal-2",
      conversationId: "conversation-1",
    }, []);
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    expect(container.querySelector(".chat__row--sent")?.textContent).toContain("Now lint");
  });

  describe("during a turn", () => {
    const working = (overrides: Partial<AgentRuntimeState> = {}) =>
      runtime({ activity: "working", programStatus: "working", ...overrides });
    const sendLabel = (container: HTMLElement) =>
      container.querySelector(".chat__send")?.getAttribute("aria-label");

    it("sends at once where the computer takes it, one message at a time", async () => {
      const fetch = vi.fn<ChatViewOptions["fetch"]>(async () => TRANSCRIPT);
      const { options, container } = open({ fetch, promptWhileWorking: true });
      controller?.setVisible(true);
      await flush();
      controller?.observe(working());
      expect(sendLabel(container)).toBe(t("chat.composer.send"));

      type(container, "Also lint");
      await flush();
      expect(options.send).toHaveBeenCalledWith("Also lint", {
        terminalEpoch: "terminal-2",
        conversationId: "conversation-1",
      }, []);
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain(
        t("chat.sentWhileWorking"),
      );

      // Until the agent takes it up, the next one waits on the phone for idle.
      expect(sendLabel(container)).toBe(t("chat.composer.queue"));
      type(container, "And format");
      controller?.observe(working({ revision: "2" }));
      await flush();
      expect(options.send).toHaveBeenCalledTimes(1);
      expect(container.querySelector(".chat__row--queued")?.textContent).toContain("And format");
      // The first stays in sight above it until the transcript shows it.
      const outgoing = [...container.querySelectorAll(".chat__row--sent, .chat__row--queued")];
      expect(outgoing.map((row) => row.classList.contains("chat__row--sent"))).toEqual([true, false]);
      expect(outgoing[0].textContent).toContain("Also lint");

      fetch.mockResolvedValueOnce({
        ...TRANSCRIPT,
        entries: [...TRANSCRIPT.entries, { role: "user", text: "Also lint" }],
        cursor: { ...CURSOR, turn_completed_count: 2 },
      });
      controller?.observe(runtime({ turnCompletedCount: "2" }));
      await flush();
      expect(options.send).toHaveBeenCalledTimes(2);
      expect(options.send).toHaveBeenLastCalledWith("And format", expect.anything(), []);
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain(t("chat.sent"));
      expect(container.querySelector(".chat__row--sent")?.textContent).not.toContain(
        t("chat.sentWhileWorking"),
      );
    });

    it("shows the compaction row only when the terminal status is not saying it", async () => {
      const { container, controller } = open({
        load: { hubId: "hub", target: { agentId: "agent", boxId: "box" } },
        watch: async (_, read) => {
          read({ agent_load_v1: true, agent_load: {
            can_handover: false, can_compact: false, handover: { episode: "job", state: "compacting" },
          } });
          return () => {};
        },
      });
      controller.observe(runtime({ compactingSinceMs: 1 }));
      controller.setVisible(true);
      const line = t("common.compactingConversation");
      expect(container.querySelector(".agent-load")?.textContent).toBe(line);
      await flush();
      expect(container.querySelector(".chat__status")?.textContent).toContain(line);
      expect(container.querySelector(".agent-load:not([hidden])")).toBeNull();
      controller.observe(runtime());
      expect(container.querySelector(".agent-load:not([hidden])")?.textContent).toBe(line);
    });

    it("updates only the minute while the terminal reports no output and clears it when the time goes", async () => {
      vi.useFakeTimers();
      const { container, controller } = open();
      controller.observe(working());
      controller.setVisible(true);
      await vi.advanceTimersByTimeAsync(0);
      const status = container.querySelector(".chat__status")!;
      expect(status.textContent).toBe(t("chat.status.working"));

      const quietSinceMs = Date.now() - 83 * MINUTE;
      controller.observe(working({ quietSinceMs }));
      const words = status.querySelector(".working-turn--quiet");
      const why = status.querySelector(".working-turn__description");
      expect(words?.textContent).toBe("No output · 1 hr 23 min");
      expect(status.getAttribute("role")).toBe("status");
      expect(status.querySelector(".dure-loader")).toBeNull();
      expect(why?.textContent).toBe(t("agents.progress.noOutputDescription", { check: "Open its terminal to check." }));
      expect(words?.querySelector('[aria-live="off"]')?.textContent).toBe(" · 1 hr 23 min");

      await vi.advanceTimersByTimeAsync(MINUTE);
      expect(words?.textContent).toBe("No output · 1 hr 24 min");
      expect(status.querySelector(".working-turn--quiet")).toBe(words);
      expect(status.querySelector(".working-turn__description")).toBe(why);
      controller.observe(working({ quietSinceMs: quietSinceMs + 2 * MINUTE }));
      expect(words?.textContent).toBe("No output · 1 hr 22 min");
      controller.observe(working());
      expect(status.textContent).toBe(t("chat.status.working"));
      expect(status.querySelector(".dure-loader")).not.toBeNull();
    });

    it("defers to compaction and shows no silence outside a connected working turn", async () => {
      const { container, controller } = open({ now: () => 90 * MINUTE });
      controller.setVisible(true);
      await flush();
      const quiet = working({ quietSinceMs: MINUTE });
      const status = container.querySelector(".chat__status")!;
      controller.observe({ ...quiet, compactingSinceMs: 88 * MINUTE });
      expect(status.textContent).toBe("Compacting its conversation · 2 min");
      for (const next of [
        working({ ...quiet, attention: "input_required" }),
        working({ ...quiet, attention: "approval_required" }),
        working({ ...quiet, backgroundWork: true }),
        runtime({ ...quiet, activity: "waiting" }),
        runtime({ ...quiet, lifecycle: "exited" }),
        undefined,
      ]) {
        controller.observe(quiet);
        expect(status.textContent).toContain("No output");
        controller.observe(next);
        expect(status.querySelector(".working-turn--quiet, .working-turn__description")).toBeNull();
      }
    });

    it("uses the compaction clock for a manual compaction at rest and during a turn", async () => {
      const { container } = open({ now: () => 3 * MINUTE });
      controller?.setVisible(true);
      await flush();
      for (const activity of ["waiting", "working"] as const) {
        controller?.observe(runtime({ activity, compactingSinceMs: MINUTE }));
        expect(container.querySelector(".chat__status")?.textContent).toContain("Compacting its conversation · 2 min");
      }
      controller?.observe(runtime());
      expect(container.querySelector(".chat__status")?.textContent).not.toContain("Compacting");
    });

    it("names the agent generically without a name and omits the first minute", async () => {
      const { container } = open({ promptWhileWorking: true, now: () => MINUTE });
      controller?.observe(working({ compactingSinceMs: 1 }));
      type(container, "Also lint");
      await flush();
      expect(container.querySelector(".chat__row--sent .chat__meta")?.textContent).toBe("The agent reads it once it has compacted.");
      expect(container.querySelector(".chat__status")?.textContent).toBe("Compacting its conversation");
    });

    it("explains a compaction without changing where the message waits", async () => {
      const { options, container } = open({ agentName: "reader", promptWhileWorking: true });
      controller?.observe(working({ compactingSinceMs: Date.now() }));
      type(container, "Also lint");
      await flush();
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain("reader reads it once it has compacted.");
      type(container, "And format");
      await flush();
      expect(options.send).toHaveBeenCalledTimes(1);
      expect(container.querySelector(".chat__row--queued")?.textContent).toContain("Queued on this phone · sends after compaction");
    });

    it("waits for idle where the computer does not take a prompt during a turn", async () => {
      const { options, container } = open();
      controller?.observe(working());
      expect(sendLabel(container)).toBe(t("chat.composer.queue"));
      type(container, "Now lint");
      await flush();
      expect(options.send).not.toHaveBeenCalled();
      // One caption line says where it waits and when it goes; the field's
      // placeholder stays true whatever happens to a message.
      const caption = container.querySelector(".chat__row--queued .chat__meta-text");
      expect(caption?.childElementCount).toBe(1);
      expect(caption?.textContent).toBe(t("chat.queue.queued"));
      expect(composer(container).placeholder).toBe(t("chat.composer.placeholder"));
    });

    /** #1749: the wait belongs to the state, not to the placeholder. */
    it("says over the field that a message would wait, only while it would", async () => {
      const hint = (container: HTMLElement) => {
        const line = container.querySelector<HTMLElement>(".chat__hint");
        return line && !line.hidden ? line.textContent : undefined;
      };
      const { container } = open();
      controller?.observe(runtime());
      expect(hint(container)).toBeUndefined();

      controller?.observe(working());
      expect(hint(container)).toBe(t("chat.composer.waits"));
      // The field names it for a screen reader.
      const described = composer(container).getAttribute("aria-describedby");
      expect(described && document.getElementById(described)?.textContent).toBe(t("chat.composer.waits"));

      // A queued message says it in its own caption.
      type(container, "Now lint");
      await flush();
      expect(hint(container)).toBeUndefined();
      container.querySelector<HTMLButtonElement>(".chat__row--queued .chat__meta-link:last-child")?.click();
      expect(container.querySelector(".chat__row--queued")).toBeNull();
      expect(hint(container)).toBe(t("chat.composer.waits"));

      // Feedback on a send takes the place over the field while it shows.
      type(container, "\u0007");
      expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.problem.control"));
      expect(hint(container)).toBeUndefined();
    });

    it("says nothing over the field where the computer takes a message during the turn", () => {
      const { container } = open({ promptWhileWorking: true });
      controller?.observe(working());
      expect(container.querySelector<HTMLElement>(".chat__hint")?.hidden).toBe(true);
      expect(composer(container).getAttribute("aria-describedby")).not.toBeNull();
      const described = composer(container).getAttribute("aria-describedby") ?? "";
      expect(document.getElementById(described)?.textContent).toBe("");
    });

    /** The next message waits on the phone until the agent takes up the first. */
    it("says a message would wait once one sent during the turn is not in the transcript yet", async () => {
      const { options, container } = open({ promptWhileWorking: true });
      controller?.setVisible(true);
      await flush();
      controller?.observe(working());
      type(container, "Also lint");
      await flush();
      expect(options.send).toHaveBeenCalledTimes(1);
      expect(sendLabel(container)).toBe(t("chat.composer.queue"));
      const hint = container.querySelector<HTMLElement>(".chat__hint");
      expect(hint?.hidden).toBe(false);
      expect(hint?.textContent).toBe(t("chat.composer.waits"));
    });

    /** The Host admits during a turn only on the program's own word that it works. */
    it("holds a prompt until the program reports it works", async () => {
      const { options, container } = open({ promptWhileWorking: true });
      controller?.observe(working({ programStatus: undefined }));
      type(container, "Now lint");
      await flush();
      expect(options.send).not.toHaveBeenCalled();

      controller?.observe(working({ revision: "2" }));
      await flush();
      expect(options.send).toHaveBeenCalledWith("Now lint", expect.anything(), []);
    });

    it("tries a prompt the computer kept again on the retry floor, not on each step", async () => {
      vi.useFakeTimers();
      const send = vi
        .fn<ChatViewOptions["send"]>()
        .mockResolvedValueOnce({ state: "refused", code: "not_idle" })
        .mockResolvedValueOnce({ state: "written_to_pty", record_id: "r-2" });
      const { container } = open({ send, promptWhileWorking: true, pollIntervalMs: 20 });
      controller?.observe(working());
      type(container, "deploy");
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(1);
      for (const revision of ["2", "3", "4"]) controller?.observe(working({ revision }));
      await vi.advanceTimersByTimeAsync(19);
      expect(send).toHaveBeenCalledTimes(1);
      expect(container.querySelector(".chat__row--queued")).not.toBeNull();

      await vi.advanceTimersByTimeAsync(1);
      expect(send).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(20);
      expect(send).toHaveBeenCalledTimes(2);
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain("deploy");
    });

    /** A permission dialog that raced the send: the floor must not lapse behind it. */
    it("keeps the retry floor due through an approval, and sends once when the turn goes on", async () => {
      vi.useFakeTimers();
      const send = vi
        .fn<ChatViewOptions["send"]>()
        .mockResolvedValueOnce({ state: "refused", code: "attention_pending" })
        .mockResolvedValueOnce({ state: "written_to_pty", record_id: "r-2" });
      const { container } = open({ send, promptWhileWorking: true, pollIntervalMs: 20 });
      controller?.observe(working());
      type(container, "deploy");
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(1);

      // The floor comes due while the approval is open: nothing goes.
      controller?.observe(working({ revision: "2", attention: "approval_required" }));
      await vi.advanceTimersByTimeAsync(40);
      expect(send).toHaveBeenCalledTimes(1);

      // Answered, the turn goes on: it is tried once, not on every step.
      controller?.observe(working({ revision: "3" }));
      controller?.observe(working({ revision: "4" }));
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(2);
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain("deploy");
    });

    it("withdraws the mid-turn offer when the server did not negotiate it, and delivers once at idle (#2336)", async () => {
      vi.useFakeTimers();
      const send = vi
        .fn<ChatViewOptions["send"]>()
        .mockResolvedValueOnce({
          state: "refused",
          code: "not_idle",
          prompt_while_working_negotiated: false,
        })
        .mockResolvedValueOnce({ state: "written_to_pty", record_id: "r-2" })
        .mockResolvedValueOnce({ state: "written_to_pty", record_id: "r-3" });
      const { container } = open({ send, promptWhileWorking: true, pollIntervalMs: 20 });
      controller?.observe(working());
      type(container, "deploy");
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(1);
      expect(container.querySelector(".chat__row--queued")?.textContent).toContain(t("chat.queue.queued"));
      expect(container.querySelector(".chat__row--queued")?.textContent).not.toContain(t("chat.queue.sending"));

      // Waiting past multiple poll intervals and working steps makes no further dials.
      for (const revision of ["2", "3", "4"]) controller?.observe(working({ revision }));
      await vi.advanceTimersByTimeAsync(65);
      expect(send).toHaveBeenCalledTimes(1);

      // Idle delivers the queued prompt once.
      controller?.observe(runtime({ turnCompletedCount: "2" }));
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(2);
      expect(container.querySelector(".chat__row--sent")?.textContent).toContain("deploy");

      // A later turn on the same chat queues immediately without dialing or showing "Sending...".
      controller?.observe(working({ revision: "5", turnCompletedCount: "2" }));
      type(container, "second");
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(2);
      expect(container.querySelector(".chat__row--queued")?.textContent).toContain(t("chat.queue.queued"));
      expect(container.querySelector(".chat__row--queued")?.textContent).not.toContain(t("chat.queue.sending"));

      controller?.observe(runtime({ turnCompletedCount: "3" }));
      await vi.advanceTimersByTimeAsync(0);
      expect(send).toHaveBeenCalledTimes(3);
    });
  });

  it("keeps the sent bubble until a read shows the prompt's own turn", async () => {
    const fetch = vi.fn<ChatViewOptions["fetch"]>(async () => TRANSCRIPT);
    const { container } = open({ fetch });
    controller?.setVisible(true);
    await flush();
    // The last read saw one turn; the session has since completed three.
    controller?.observe(runtime({ activity: "working", turnCompletedCount: "3" }));
    type(container, "Deploy");
    fetch.mockResolvedValueOnce({ ...TRANSCRIPT, cursor: { ...CURSOR, turn_completed_count: 3 } });
    controller?.observe(runtime({ turnCompletedCount: "3" }));
    await flush();
    // Delivered, and the read that followed only caught up with the turns before it.
    expect(container.querySelector(".chat__row--sent")).not.toBeNull();
    fetch.mockResolvedValueOnce({
      ...TRANSCRIPT,
      entries: [...TRANSCRIPT.entries, { role: "user", text: "Deploy" }],
      cursor: { ...CURSOR, turn_completed_count: 4 },
    });
    controller?.observe(runtime({ turnCompletedCount: "4" }));
    await flush();
    expect(container.querySelector(".chat__row--sent")).toBeNull();
  });

  it("does not deliver while attention is pending, and offers the terminal", async () => {
    const { options, container } = open();
    controller?.observe(runtime({ attention: "approval_required" }));
    type(container, "continue");
    await flush();
    expect(options.send).not.toHaveBeenCalled();
    const attention = container.querySelector<HTMLElement>(".chat__attention");
    expect(attention?.hidden).toBe(false);
    container.querySelector<HTMLButtonElement>(".chat__attention-action")?.click();
    expect(options.openTerminal).toHaveBeenCalled();
  });

  it("says how many messages unsent text in the terminal holds, not that the agent asks", () => {
    const { container } = open();
    controller?.observe(
      runtime({
        attention: "input_required",
        attentionId: "attention-6",
        inputReason: "held_prompts",
        heldPrompts: { count: 624 },
      }),
    );
    const attention = container.querySelector<HTMLElement>(".chat__attention");
    expect(attention?.hidden).toBe(false);
    expect(attention?.textContent).toContain(t("chat.attention.heldPrompts.other", { n: 624 }));
    expect(attention?.textContent).not.toContain(t("chat.attention.asking"));
    controller?.observe(runtime({ revision: "2", attention: "input_required", attentionId: "attention-7" }));
    expect(attention?.textContent).toContain(t("chat.attention.asking"));
    controller?.observe(
      runtime({
        revision: "3",
        attention: "input_required",
        attentionId: "attention-8",
        inputReason: "terminal_dialog",
      }),
    );
    expect(attention?.textContent).toContain(t("chat.attention.dialog"));
    controller?.observe(
      runtime({
        revision: "4",
        attention: "input_required",
        attentionId: "attention-9",
        inputReason: "first_run_prompt",
      }),
    );
    expect(attention?.textContent).toContain(t("chat.attention.codeMode"));
    controller?.observe(
      runtime({
        revision: "5",
        attention: "input_required",
        attentionId: "attention-10",
        inputReason: "start_held",
      }),
    );
    expect(attention?.textContent).toContain(t("chat.attention.startHeld"));
  });

  it("says why a terminal turn failed beside the composer", async () => {
    const { container } = open();
    controller?.setVisible(true);
    for (const [turnFailure, key] of [
      ["rate_limit", "agents.chat.turnFailure.rateLimit"],
      ["usage_limit", "agents.chat.turnFailure.usageLimit"],
      ["provider_error", "agents.chat.turnFailure.providerError"],
      [undefined, "agents.chat.lifecycle.turn_failed"],
    ] as const) {
      controller?.observe(runtime({ attention: "error", turnFailure }));
      await flush();
      expect(container.querySelector(".chat__attention")?.textContent).toContain(t(key));
    }
  });

  it("sends after a turn that ended on a provider error, and still says the agent reported it", async () => {
    const { options, container } = open();
    controller?.observe(runtime({ attention: "error", attentionId: "attention-7" }));
    controller?.setVisible(true);
    await flush();
    const attention = container.querySelector<HTMLElement>(".chat__attention");
    expect(attention?.hidden).toBe(false);
    expect(attention?.textContent).toContain(t("agents.chat.lifecycle.turn_failed"));

    type(container, "retry");
    await flush();
    expect(options.send).toHaveBeenCalledWith("retry", {
      terminalEpoch: "terminal-2",
      conversationId: "conversation-1",
    }, []);
    expect(container.querySelector(".chat__row--sent")?.textContent).toContain("retry");
  });

  it("offers Always allow beside the rule it saves, in one column with Allow once on top", async () => {
    vi.useFakeTimers();
    const answerApproval = vi.fn<NonNullable<ChatViewOptions["answerApproval"]>>(async () => undefined);
    const { container } = open({ answerApproval });
    const asking = (alwaysRule?: string) =>
      runtime({
        attention: "approval_required",
        attentionId: "attention-3",
        approvalRequest: {
          toolName: "Bash",
          summary: "npm run build",
          choices: ["approve", "deny"],
          dialogName: "approve Bash: npm run build",
          whole: true,
          ...(alwaysRule ? { alwaysRule } : {}),
        },
      });
    controller?.observe(asking());
    const card = container.querySelector<HTMLElement>(".chat__approval")!;
    const labels = () => [...card.querySelectorAll(".chat__approval-action")].map((button) => button.textContent);
    expect(labels()).toEqual([t("chat.approval.deny"), t("chat.approval.approve")]);
    expect(card.querySelector<HTMLElement>(".chat__approval-always")?.hidden).toBe(true);
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);

    // The rule settles on the dialog and comes with Always allow.
    controller?.observe(asking("Bash(*)"));
    const line = card.querySelector<HTMLElement>(".chat__approval-always")!;
    expect(line.hidden).toBe(false);
    expect(line.querySelector("code")?.textContent).toBe("Bash(*)");
    expect(labels()).toEqual([t("chat.approval.approve"), t("chat.approval.approve_always"), t("chat.approval.deny")]);
    expect(card.querySelector(".chat__approval-actions")?.classList.contains("chat__approval-actions--column")).toBe(true);
    const always = [...card.querySelectorAll<HTMLButtonElement>(".chat__approval-action")][1];
    // The answers moved: a press now is for what stood there before.
    expect(always.disabled).toBe(true);
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    expect(always.disabled).toBe(false);
    always.click();
    expect(answerApproval).toHaveBeenCalledWith("attention-3", "approve_always", "terminal-1", {
      scope: "always",
      rule: "Bash(*)",
    });
  });

  it("shows a pending approval with what it asks, and answers it once", async () => {
    vi.useFakeTimers();
    const answers: ((answer: AgentPromptAnswer | undefined) => void)[] = [];
    const answerApproval = vi.fn<NonNullable<ChatViewOptions["answerApproval"]>>(
      () => new Promise((resolve) => answers.push(resolve)),
    );
    const { container } = open({ answerApproval });
    const asking = runtime({
      attention: "approval_required",
      attentionId: "attention-3",
      approvalRequest: {
        toolName: "Bash",
        summary: "cargo test",
        choices: ["approve", "deny"],
        dialogName: "approve Bash: cargo test",
      },
    });
    controller?.observe(asking);
    const card = container.querySelector<HTMLElement>(".chat__approval");
    expect([card?.hidden, card?.dataset.request]).toEqual([false, expect.stringContaining("attention-3")]);
    expect(card?.querySelector(".chat__approval-summary")?.textContent).toBe("cargo test");
    expect(container.querySelector<HTMLElement>(".chat__attention")?.hidden).toBe(true);
    const labels = [...(card?.querySelectorAll(".chat__approval-action") ?? [])].map((button) => button.textContent);
    expect(labels).toEqual([t("chat.approval.deny"), t("chat.approval.approve")]);
    expect(card?.querySelector<HTMLElement>(".chat__approval-elsewhere")?.hidden).toBe(true);

    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    card?.querySelector<HTMLButtonElement>(".chat__approval-action--primary")?.click();
    card?.querySelector<HTMLButtonElement>(".chat__approval-action--primary")?.click();
    expect(answerApproval).toHaveBeenCalledTimes(1);
    expect(answerApproval).toHaveBeenCalledWith("attention-3", "approve", "terminal-1", { scope: "once", partial: true });
    answers.shift()?.({ state: "written_to_pty", record_id: "r-9" });
    await vi.advanceTimersByTimeAsync(0);
    expect(container.querySelector<HTMLElement>(".chat__approval")?.hidden).toBe(true);
  });

  it("reads another request from its first line, and keeps the place in one", () => {
    const { container } = open({ answerApproval: vi.fn() });
    const ask = (attentionId: string) =>
      controller?.observe(
        runtime({
          attention: "approval_required",
          attentionId,
          approvalRequest: { toolName: "Bash", choices: ["approve", "deny"], dialogName: "approve Bash: ls" },
        }),
      );
    const card = container.querySelector<HTMLElement>(".chat__approval")!;
    ask("attention-3");
    card.scrollTop = 80;
    ask("attention-3");
    expect(card.scrollTop).toBe(80);
    ask("attention-4");
    expect(card.scrollTop).toBe(0);
  });

  it("takes no press meant for the request that stood there before", async () => {
    vi.useFakeTimers();
    const answerApproval = vi.fn<NonNullable<ChatViewOptions["answerApproval"]>>(async () => ({
      state: "written_to_pty",
      record_id: "r-9",
    }));
    let terminal = "terminal-2";
    const fetch = vi.fn(async () => ({ ...TRANSCRIPT, cursor: { ...CURSOR, terminal_epoch: terminal } }));
    const { container } = open({ answerApproval, fetch });
    await vi.advanceTimersByTimeAsync(0);
    const ask = (attentionId: string) =>
      controller?.observe(
        runtime({
          attention: "approval_required",
          attentionId,
          approvalRequest: { toolName: "Bash", choices: ["approve", "deny"], dialogName: "approve Bash: ls" },
        }),
      );
    const allow = () => container.querySelector<HTMLButtonElement>(".chat__approval-action--primary")!;
    const pointer = (type: string, detail = 0) =>
      allow().dispatchEvent(new MouseEvent(type, { bubbles: true, detail }));

    // The finger goes down on one request and up on the next.
    ask("attention-3");
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    pointer("pointerdown");
    ask("attention-4");
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    pointer("click", 1);
    expect(answerApproval).not.toHaveBeenCalled();

    // A double press: the first answer lands before the second press.
    pointer("pointerdown");
    pointer("click", 1);
    await vi.advanceTimersByTimeAsync(0);
    ask("attention-5");
    expect(allow().disabled).toBe(true);
    pointer("pointerdown");
    pointer("click", 1);
    await vi.advanceTimersByTimeAsync(0);
    expect(answerApproval.mock.calls.map(([attentionId]) => attentionId)).toEqual(["attention-4"]);

    // The next terminal counts its ids anew: that request is another one.
    const again = { attention: "approval_required", attentionId: "attention-4" } as const;
    const approvalRequest = { toolName: "Bash", choices: ["approve", "deny"], dialogName: "approve Bash: ls" } as const;
    controller?.observe(runtime({ ...again, approvalRequest }));
    expect(container.querySelector<HTMLElement>(".chat__approval")?.hidden).toBe(true);
    terminal = "terminal-3";
    controller?.setVisible(false);
    controller?.setVisible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(container.querySelector<HTMLElement>(".chat__approval")?.hidden).toBe(false);
    expect(allow().disabled).toBe(true);
  });

  it("shows a request that is answered in the terminal without answers", () => {
    const answerApproval = vi.fn<NonNullable<ChatViewOptions["answerApproval"]>>();
    const { options, container } = open({ answerApproval });
    controller?.observe(
      runtime({
        attention: "approval_required",
        attentionId: "attention-3",
        approvalRequest: { toolName: "Bash", summary: "cargo test", choices: [] },
      }),
    );
    const card = container.querySelector<HTMLElement>(".chat__approval");
    expect(card?.hidden).toBe(false);
    expect(card?.querySelector(".chat__approval-summary")?.textContent).toBe("cargo test");
    const elsewhere = card?.querySelector<HTMLElement>(".chat__approval-elsewhere");
    expect(elsewhere?.hidden).toBe(false);
    expect(elsewhere?.textContent).toBe(t("chat.approval.inTerminal"));
    expect([...(card?.querySelectorAll("button") ?? [])].map((button) => button.textContent)).toEqual([
      t("chat.openTerminal"),
    ]);
    card?.querySelector<HTMLButtonElement>("button")?.click();
    expect(options.openTerminal).toHaveBeenCalled();
    expect(answerApproval).not.toHaveBeenCalled();
  });

  it("says why an answer did not land and keeps the terminal one tap away", async () => {
    vi.useFakeTimers();
    const answerApproval = vi.fn<NonNullable<ChatViewOptions["answerApproval"]>>(async () => ({
      state: "refused",
      code: "attention_changed",
    }));
    const { options, container } = open({ answerApproval });
    controller?.observe(
      runtime({
        attention: "approval_required",
        attentionId: "attention-3",
        approvalRequest: { toolName: "Bash", choices: ["approve", "deny"], dialogName: "approve Bash: ls" },
      }),
    );
    vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
    container.querySelector<HTMLButtonElement>(".chat__approval-action")?.click();
    await vi.advanceTimersByTimeAsync(0);
    const problem = container.querySelector<HTMLElement>(".chat__approval-problem");
    expect(problem?.hidden).toBe(false);
    expect(problem?.textContent).toBe(t("chat.approval.changed"));
    container.querySelector<HTMLButtonElement>(".approval-unshown")?.click();
    expect(options.openTerminal).toHaveBeenCalled();
  });

  it("leaves an approval to the terminal when the computer cannot answer it", () => {
    const { container } = open();
    controller?.observe(
      runtime({
        attention: "approval_required",
        attentionId: "attention-3",
        approvalRequest: { toolName: "Bash", choices: ["approve", "deny"], dialogName: "approve Bash: ls" },
      }),
    );
    expect(container.querySelector<HTMLElement>(".chat__approval")?.hidden).toBe(true);
    expect(container.querySelector<HTMLElement>(".chat__attention")?.hidden).toBe(false);
  });

  it("keeps the queued prompt's buttons in place while progress arrives", async () => {
    const { container } = open();
    controller?.observe(runtime({ activity: "working" }));
    type(container, "next");
    const edit = container.querySelector(".chat__row--queued .chat__meta-link");
    controller?.observe(runtime({ activity: "working", revision: "2" }));
    controller?.observe(runtime({ activity: "working", revision: "3" }));
    expect(container.querySelector(".chat__row--queued .chat__meta-link")).toBe(edit);
  });

  it("edits and cancels a queued prompt", async () => {
    const { container } = open();
    controller?.observe(runtime({ activity: "working" }));
    type(container, "first");
    const input = composer(container);
    input.value = "draft";
    const [edit, cancel] = container.querySelectorAll<HTMLButtonElement>(
      ".chat__row--queued .chat__meta-link",
    );
    expect(cancel).toBeDefined();
    // One pair, so a line too narrow for both moves them together.
    expect(edit.parentElement).toBe(cancel.parentElement);
    expect(edit.parentElement?.classList.contains("chat__meta-links")).toBe(true);
    edit.click();
    expect(input.value).toBe("first\n\ndraft");
    expect(container.querySelector(".chat__row--queued")).toBeNull();
    expect(loadChatEntry(localStorage, key)).toBeUndefined();

    type(container, "again");
    container
      .querySelectorAll<HTMLButtonElement>(".chat__row--queued .chat__meta-link")[1]
      ?.click();
    expect(container.querySelector(".chat__row--queued")).toBeNull();
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  it("keeps a not-now refusal queued and stops on a changed conversation", async () => {
    const send = vi
      .fn<ChatViewOptions["send"]>()
      .mockResolvedValueOnce({ state: "refused", code: "not_idle" })
      .mockResolvedValueOnce({ state: "refused", code: "identity_changed" });
    const { container } = open({ send });
    controller?.observe(runtime());
    type(container, "deploy");
    await flush();
    expect(send).toHaveBeenCalledTimes(1);
    expect(container.querySelector(".chat__row--queued")).not.toBeNull();

    controller?.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
    expect(container.querySelector(".chat__row--queued")).toBeNull();
    expect(composer(container).value).toBe("deploy");
    expect(container.querySelector(".chat__note")?.textContent).toBe(
      t("chat.returned.identityChanged"),
    );
  });

  it("never sends again by itself after an error that may hide a written prompt", async () => {
    const send = vi.fn<ChatViewOptions["send"]>(async () => {
      throw { code: "hub_join", message: "the task panicked" };
    });
    const { container } = open({ send });
    controller?.observe(runtime());
    type(container, "migrate");
    await flush();
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(send).toHaveBeenCalledTimes(1);
    expect(composer(container).value).toBe("migrate");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.uncertain"));
  });

  it("keeps text given back to the composer across closes until it is sent or cleared", async () => {
    const send = vi.fn<ChatViewOptions["send"]>(async () => ({
      state: "refused" as const,
      code: "identity_changed" as const,
    }));
    const first = open({ send });
    controller?.observe(runtime());
    type(first.container, "deploy");
    await flush();
    leave(first);

    const second = open();
    expect(composer(second.container).value).toBe("deploy");
    expect(second.container.querySelector(".chat__note")?.textContent).toBe(
      t("chat.returned.identityChanged"),
    );
    // Edited, it stays given back.
    const input = composer(second.container);
    input.value = "deploy to staging";
    input.dispatchEvent(new Event("input"));
    leave(second);

    const third = open();
    expect(composer(third.container).value).toBe("deploy to staging");
    // Cleared, it is discarded.
    const cleared = composer(third.container);
    cleared.value = "";
    cleared.dispatchEvent(new Event("input"));
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  it("delivers a prompt queued in an earlier run when the agent is idle", async () => {
    const earlier = open();
    controller?.observe(runtime({ activity: "working" }));
    type(earlier.container, "left over");
    leave(earlier);

    const { options, container } = open();
    expect(container.querySelector(".chat__row--queued")?.textContent).toContain("left over");
    controller?.observe(runtime());
    await flush();
    expect(options.send).toHaveBeenCalledWith("left over", { terminalEpoch: "terminal-1" }, []);
  });

  it("hands a delivery in flight to the session's next controller, which settles it once", async () => {
    const held = heldSend();
    const first = open({ send: held.send });
    controller?.observe(runtime());
    type(first.container, "ship it");
    await flush();
    expect(held.send).toHaveBeenCalledTimes(1);
    leave(first);

    const second = open();
    expect(second.container.querySelector(".chat__row--queued")?.textContent).toContain(
      t("chat.queue.sending"),
    );
    controller?.observe(runtime());
    await flush();
    // Not taken for a closed app's leftover, and not sent again.
    expect(second.options.send).not.toHaveBeenCalled();
    expect(composer(second.container).value).toBe("");

    held.answer({ state: "written_to_pty", record_id: "r-1" });
    await flush();
    expect(second.container.querySelector(".chat__row--queued")).toBeNull();
    expect(second.container.querySelector(".chat__row--sent")?.textContent).toContain("ship it");
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(second.options.send).not.toHaveBeenCalled();
  });

  it("settles a delivery its controller left, when nobody came back for it", async () => {
    const held = heldSend();
    const first = open({ send: held.send });
    controller?.observe(runtime());
    type(first.container, "ship it");
    await flush();
    leave(first);
    held.answer({ state: "written_to_pty", record_id: "r-1" });
    await flush();
    expect(loadChatEntry(localStorage, key)).toBeUndefined();

    const second = open();
    controller?.observe(runtime());
    await flush();
    expect(second.options.send).not.toHaveBeenCalled();
    expect(second.container.querySelector(".chat__row--queued")).toBeNull();
  });

  it("keeps a prompt added while another is being delivered", async () => {
    const held = heldSend();
    const { container } = open({ send: held.send });
    controller?.observe(runtime());
    type(container, "first");
    await flush();
    expect(held.send).toHaveBeenCalledTimes(1);
    type(container, "second");
    held.answer({ state: "written_to_pty", record_id: "r-1" });
    await flush();
    // The first went; the second goes next while the agent is still idle.
    expect(held.send).toHaveBeenCalledTimes(2);
    expect(held.send.mock.calls[1][0]).toBe("second");
  });

  it("gives a prompt a closed app left mid-delivery back to the composer, and keeps it there", async () => {
    // What a closed app leaves: the prompt, marked as on its way, and no flight.
    localStorage.setItem(
      "dure.chat.queue.v1",
      JSON.stringify({
        version: 1,
        prompts: {
          [key]: {
            kind: "queued",
            text: "maybe written",
            target: { terminalEpoch: "terminal-1" },
            queuedAtMs: 1,
            sending: true,
          },
        },
      }),
    );
    const reopened = open();
    controller?.observe(runtime());
    await flush();
    expect(reopened.options.send).not.toHaveBeenCalled();
    expect(composer(reopened.container).value).toBe("maybe written");
    expect(reopened.container.querySelector(".chat__note")?.textContent).toBe(
      t("chat.returned.uncertain"),
    );
    // Closed again before anyone acted on it: still there, still said so.
    leave(reopened);
    const again = open();
    controller?.observe(runtime());
    await flush();
    expect(again.options.send).not.toHaveBeenCalled();
    expect(composer(again.container).value).toBe("maybe written");
    expect(again.container.querySelector(".chat__note")?.textContent).toBe(
      t("chat.returned.uncertain"),
    );
  });

  it("keeps the field focused, with its selection, when a render moves it", async () => {
    const { container } = open();
    const input = composer(container);
    input.value = "half a wor";
    input.focus();
    input.setSelectionRange(5, 5);
    // The app replaces its tree on every render and mounts the chat again.
    container.remove();
    const next = document.createElement("div");
    document.body.append(next);
    controller?.mount(next);
    await flush();
    expect(document.activeElement).toBe(input);
    expect(input.selectionStart).toBe(5);
    expect(input.value).toBe("half a wor");
  });

  it("does not take focus back after the person switched to the terminal", async () => {
    const { container } = open();
    controller?.setVisible(true);
    const input = composer(container);
    input.focus();
    controller?.setVisible(false);
    container.remove();
    const next = document.createElement("div");
    document.body.append(next);
    controller?.mount(next);
    await flush();
    expect(document.activeElement).not.toBe(input);
  });

  it("treats a silent close as a failed ask, and suggests updating only after several", async () => {
    const { options, container } = open({
      fetch: vi.fn(async () => {
        throw { code: "conversation_no_answer", message: "closed" };
      }),
    });
    controller?.observe(runtime());
    controller?.setVisible(true);
    await flush();
    expect(container.querySelector(".chat__status")?.textContent).toBe(t("chat.wait.unreachable"));
    for (let ask = 1; ask < SILENT_CLOSES_BEFORE_UPDATE; ask += 1) {
      controller?.observe(runtime({ turnCompletedCount: String(ask + 1) }));
      await flush();
    }
    expect(container.querySelector(".chat__status")?.textContent).toBe(t("chat.wait.noAnswer"));
    // The chat stays: no forced switch to the terminal.
    expect(options.fallBack).not.toHaveBeenCalled();
  });

  it("refuses a prompt over the limit inline and keeps the text", async () => {
    const { options, container } = open();
    controller?.observe(runtime());
    type(container, "x".repeat(4_000));
    await flush();
    expect(options.send).not.toHaveBeenCalled();
    expect(composer(container).value).toHaveLength(4_000);
    expect(container.querySelector<HTMLElement>(".chat__note")?.hidden).toBe(false);
  });
});

describe("background work line", () => {
  const working = () => runtime({ activity: "working" });
  const answer = () => ({
    hub_conversation_version: 1,
    outcome: "listed" as const,
    items: [{ id: "b1", kind: "shell", label: "Watch CI", started_unix_ms: Date.now() - 5_000 }],
    ended: [
      {
        id: "a1",
        kind: "subagent",
        label: "Port the parser",
        started_unix_ms: Date.now() - 4_000,
        end: { outcome: "failed", ended_unix_ms: Date.now() - 1_000 },
      },
    ],
    counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 },
  });

  beforeEach(() => {
    sessions += 1;
    key = queueKey("hub-1", "box-1", "workspace-1", `bg-session-${sessions}`);
  });
  afterEach(() => {
    controller?.dispose();
    controller = undefined;
    document.body.replaceChildren();
  });

  it("shows the states collapsed, above the composer, while the agent works", async () => {
    const backgroundWork = vi.fn(async () => answer());
    const { container } = open({ backgroundWork });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    await flush();
    const line = container.querySelector<HTMLDetailsElement>(".chat__background");
    expect(backgroundWork).toHaveBeenCalled();
    expect(line?.hidden).toBe(false);
    expect(line?.open).toBe(false);
    // A chevron says the line folds, as on the desktop.
    expect(line?.querySelector("summary .chat__background-chevron")).not.toBeNull();
    expect(line?.querySelector("summary")?.textContent).toBe(
      [t("chat.backgroundWork.running", { n: 1 }), t("chat.backgroundWork.failed", { n: 1 })].join(
        " · ",
      ),
    );
    const composer = container.querySelector(".chat__composer");
    expect(
      line && composer && line.compareDocumentPosition(composer) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // Expanded, the rows sit inside the disclosure: what runs, then what
    // ended beside it, each with its status mark.
    const rows = [...(line?.querySelectorAll<HTMLElement>(".chat__background-row") ?? [])];
    expect(rows.map((row) => [row.dataset.status, row.querySelector(".chat__background-label")?.textContent])).toEqual([
      ["running", "Watch CI"],
      ["failed", "Port the parser"],
    ]);
    expect(rows[1].querySelector(".agent-status-dot")?.getAttribute("data-agent-tone")).toBe("danger");
  });

  it("asks nothing and shows nothing while the agent waits", async () => {
    const backgroundWork = vi.fn(async () => answer());
    const { container } = open({ backgroundWork });
    controller?.observe(runtime({ activity: "waiting" }));
    controller?.setVisible(true);
    await flush();
    expect(backgroundWork).not.toHaveBeenCalled();
    expect(container.querySelector<HTMLElement>(".chat__background")?.hidden ?? true).toBe(true);
  });

  it("shows no line for a computer that does not list background work", async () => {
    const { container } = open();
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    expect(container.querySelector<HTMLElement>(".chat__background")?.hidden ?? true).toBe(true);
  });

  /** The computer's clock when it answered, and the row times it sent. */
  const COMPUTER_NOW = 1_793_600_000_000;
  const stamped = (nowUnixMs: number | undefined) => ({
    ...(nowUnixMs === undefined ? {} : { now_unix_ms: nowUnixMs }),
    hub_conversation_version: 1,
    outcome: "listed" as const,
    items: [{ id: "b1", kind: "shell", label: "Watch CI", started_unix_ms: COMPUTER_NOW - 5 * MINUTE }],
    ended: [
      {
        id: "a1",
        kind: "subagent",
        label: "Port the parser",
        started_unix_ms: COMPUTER_NOW - 4 * MINUTE,
        end: { outcome: "failed", ended_unix_ms: COMPUTER_NOW - 3 * MINUTE },
      },
    ],
    counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 },
  });
  const whens = (container: HTMLElement) =>
    [...container.querySelectorAll(".chat__background-when")].map((each) => each.textContent);
  const onComputer = (elapsedMinutes: number) => [
    t("chat.backgroundWork.runningFor", { elapsed: `${5 + elapsedMinutes} min` }),
    t("chat.backgroundWork.failedAgo", {
      age: relativeTime(COMPUTER_NOW - 3 * MINUTE, COMPUTER_NOW + elapsedMinutes * MINUTE),
    }),
  ];

  for (const [clock, skew] of [
    ["ahead of", 7 * MINUTE],
    ["behind", -7 * MINUTE],
  ] as const) {
    it(`counts the times on the computer's clock with the phone's clock minutes ${clock} it`, async () => {
      let phone = COMPUTER_NOW + skew;
      const { container } = open({ backgroundWork: async () => stamped(COMPUTER_NOW), now: () => phone });
      controller?.observe(working());
      controller?.setVisible(true);
      await flush();
      await flush();
      expect(whens(container)).toEqual(onComputer(0));
      // Between asks the times go on with the phone's clock, from the computer's reading.
      phone += 2 * MINUTE;
      controller?.observe(working());
      expect(whens(container)).toEqual(onComputer(2));
    });
  }

  it("counts on the phone's own clock for a computer that does not send its clock", async () => {
    const phone = COMPUTER_NOW + 7 * MINUTE;
    const { container } = open({ backgroundWork: async () => stamped(undefined), now: () => phone });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    await flush();
    expect(whens(container)).toEqual(onComputer(7));
  });

  it("hides the line again when the ask fails", async () => {
    const backgroundWork = vi
      .fn<() => Promise<ReturnType<typeof answer>>>()
      .mockResolvedValueOnce(answer())
      .mockRejectedValueOnce(new Error("conversation_no_answer"));
    const { container } = open({ backgroundWork });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    await flush();
    expect(container.querySelector<HTMLElement>(".chat__background")?.hidden).toBe(false);
    controller?.setVisible(false);
    controller?.setVisible(true);
    await flush();
    await flush();
    expect(container.querySelector<HTMLElement>(".chat__background")?.hidden).toBe(true);
  });
});

describe("following a working agent's transcript", () => {
  const working = () => runtime({ activity: "working", revision: "2" });
  const POSITIONED = { ...CURSOR, transcript: { offset: 100, file: "file-1" } };
  const appended = (text: string, offset: number): ConversationTranscriptAnswer => ({
    outcome: "appended",
    provider: "claude",
    conversation_id: "conversation-1",
    entries: [{ role: "agent", text }],
    history_complete: false,
    cursor: { ...CURSOR, transcript: { offset, file: "file-1" } },
  });

  /** A computer that takes every watch; `notify` speaks on the newest one. */
  function watchable() {
    const notices: ((notice: WatchNotice) => void)[] = [];
    const stops: ReturnType<typeof vi.fn>[] = [];
    const watch = vi.fn(async (onNotice: (notice: WatchNotice) => void) => {
      notices.push(onNotice);
      const stop = vi.fn();
      stops.push(stop);
      return stop;
    });
    return { watch, stops, notify: (notice: WatchNotice) => notices[notices.length - 1](notice) };
  }

  it("watches while the agent works and shows each appended message as it is told", async () => {
    const { watch, notify } = watchable();
    const fetch = vi
      .fn<ChatViewOptions["fetch"]>()
      .mockResolvedValueOnce({ ...TRANSCRIPT, cursor: POSITIONED })
      .mockResolvedValueOnce(appended("Reading the build log", 180));
    const { container } = open({ fetch, watch });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    expect(watch).toHaveBeenCalledTimes(1);

    notify("changed");
    await flush();
    expect(fetch).toHaveBeenLastCalledWith(POSITIONED);
    const rows = container.querySelectorAll(".chat__row");
    expect(rows).toHaveLength(3);
    expect(rows[2].textContent).toContain("Reading the build log");
  });

  /**
   * jsdom lays nothing out, so this does: rows 50 px tall under the "older"
   * line (20 px while shown), in a 400 px log the test scrolls.
   */
  function laidOut(container: HTMLElement) {
    const scroll = container.querySelector<HTMLElement>(".chat__scroll");
    const older = container.querySelector<HTMLElement>(".chat__older");
    const list = container.querySelector<HTMLElement>(".chat__messages");
    if (!scroll || !older || !list) throw new Error("no log");
    const ROW = 50;
    const VIEW = 400;
    let top = 0;
    const above = () => (older.hidden ? 0 : 20);
    Object.defineProperties(scroll, {
      scrollTop: { configurable: true, get: () => top, set: (value: number) => (top = Math.max(0, value)) },
      clientHeight: { configurable: true, get: () => VIEW },
      scrollHeight: { configurable: true, get: () => above() + list.childElementCount * ROW },
    });
    const box = (y: number, height: number) =>
      ({ x: 0, y, top: y, bottom: y + height, left: 0, right: 300, width: 300, height }) as DOMRect;
    const layout = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this === scroll) return box(0, VIEW);
      const index = this.parentElement === list ? [...list.children].indexOf(this) : -1;
      return index < 0 ? box(0, 0) : box(above() + index * ROW - top, ROW);
    });
    return {
      scrollTo(y: number) {
        scroll.scrollTop = y;
        scroll.dispatchEvent(new Event("scroll"));
      },
      /** The first row in view and how far from the log's top it shows. */
      firstShown() {
        const row = [...list.children].find((child) => child.getBoundingClientRect().bottom > 0);
        return { row, offset: row?.getBoundingClientRect().top };
      },
      restore: () => layout.mockRestore(),
    };
  }

  it("shows the calls between the messages as one run, and what was appended to it in place", async () => {
    const { watch, notify } = watchable();
    const withCalls: ConversationTranscriptAnswer = {
      ...TRANSCRIPT,
      tools: [
        { after_entries: 1, id: "toolu_1", name: "Read", state: "completed" },
        { after_entries: 2, id: "toolu_2", name: "Bash", state: "running" },
      ],
      cursor: { ...POSITIONED, turn_open: true },
    };
    const fetch = vi
      .fn<ChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(withCalls)
      .mockResolvedValueOnce({
        ...appended("", 180),
        entries: [],
        cursor: { ...CURSOR, turn_open: true, transcript: { offset: 180, file: "file-1" } },
        tools: [{ after_entries: 0, id: "toolu_3", name: "Edit", state: "running" }],
        tool_results: [{ id: "toolu_2", state: "failed" }],
      });
    const { container } = open({ fetch, watch });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    const line = (run: Element | undefined) =>
      (run?.querySelector(".chat__summary-line")?.textContent ?? "").replace(/\s+/g, " ").trim();
    const order = () =>
      [...container.querySelectorAll(".chat__row, .chat__tools")].map((node) =>
        node.classList.contains("chat__tools") ? line(node) : "message",
      );
    expect(order()).toEqual(["message", "Read", "message", `Bash · ${t("chat.tools.state.running")}`]);
    const first = container.querySelector(".chat__tools");

    notify("changed");
    await flush();
    expect(container.querySelector(".chat__tools")).toBe(first);
    expect(order()).toEqual([
      "message",
      "Read",
      "message",
      `Edit · ${t("chat.tools.state.running")} · ${t("chat.tools.failed.one")}`,
    ]);
    const newest = [...container.querySelectorAll<HTMLDetailsElement>("details.chat__tools")].pop();
    if (newest) {
      newest.open = true;
      newest.dispatchEvent(new Event("toggle"));
    }
    expect([...(newest?.querySelectorAll(".chat__tools-call") ?? [])].map((call) => call.textContent)).toEqual([
      `Bash${t("chat.tools.state.failed")}`,
      `Edit${t("chat.tools.state.running")}`,
    ]);
    // Never what a call ran or read.
    expect(container.textContent).not.toContain("toolu_");
  });

  it("adds an appended message without redrawing the others or moving a person reading back", async () => {
    const { watch, notify } = watchable();
    const full: ConversationTranscriptAnswer = {
      ...TRANSCRIPT,
      entries: Array.from({ length: CHAT_TRANSCRIPT_LIMIT }, (_, index) => ({
        role: index % 2 === 0 ? ("user" as const) : ("agent" as const),
        text: `Message ${index}`,
      })),
      cursor: POSITIONED,
    };
    const fetch = vi
      .fn<ChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(full)
      .mockResolvedValueOnce(appended("Reading the build log", 180));
    const { container } = open({ fetch, watch });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    const log = laidOut(container);
    try {
      log.scrollTo(1_000);
      const before = [...container.querySelectorAll(".chat__row")];
      const reading = log.firstShown();
      expect(before).toHaveLength(CHAT_TRANSCRIPT_LIMIT);
      expect(reading.row).toBe(before[20]);

      notify("changed");
      await flush();
      const after = [...container.querySelectorAll(".chat__row")];
      expect(after).toHaveLength(CHAT_TRANSCRIPT_LIMIT);
      // The oldest left the front; every other bubble is the node it was.
      expect(before[0].isConnected).toBe(false);
      for (const [index, row] of after.slice(0, -1).entries()) expect(row).toBe(before[index + 1]);
      expect(after[after.length - 1]?.textContent).toContain("Reading the build log");
      // The "older" line appeared above too; the row being read did not move.
      expect(container.querySelector<HTMLElement>(".chat__older")?.hidden).toBe(false);
      expect(log.firstShown()).toEqual(reading);
    } finally {
      log.restore();
    }
  });

  it("keeps the computer watch at rest until the chat is hidden", async () => {
    const { watch, stops } = watchable();
    open({ watch });
    controller?.observe(runtime({ activity: "waiting" }));
    controller?.setVisible(true);
    await flush();
    expect(watch).toHaveBeenCalledTimes(1);

    controller?.observe(working());
    await flush();
    expect(watch).toHaveBeenCalledTimes(1);
    controller?.observe(runtime({ activity: "waiting", turnCompletedCount: "2" }));
    expect(stops[0]).not.toHaveBeenCalled();

    controller?.observe(working());
    await flush();
    controller?.setVisible(false);
    expect(watch).toHaveBeenCalledTimes(1);
    expect(stops[0]).toHaveBeenCalledTimes(1);
  });

  it("receives an idle offer before the first transcript and hides it while the agent asks", async () => {
    const { controller, container } = open({
      fetch: () => new Promise(() => {}),
      load: { hubId: "hub", target: { agentId: "agent", boxId: "box" } },
      watch: async (_, onLoad) => {
        onLoad({ agent_load_v1: true, agent_load: {
          can_handover: true, can_compact: false, line: { episode: "long", held_up_seconds: 3600 },
        } });
        return () => {};
      },
    });
    controller.observe(runtime());
    controller.setVisible(true);
    await flush();
    const row = container.querySelector<HTMLElement>(".agent-load");
    expect(row?.textContent).toContain("Start fresh with a handover");
    controller.observe(runtime({ attention: "approval_required" }));
    expect(row?.hidden).toBe(true);
  });

  it("restores the ordinary exited state when the handover search expires", async () => {
    vi.useFakeTimers();
    const { controller, container } = open({
      load: { hubId: "hub", target: { agentId: "agent", boxId: "box" }, fresh: async () => [] },
      watch: async (_, read) => {
        read({ agent_load_v1: true, agent_load: {
          can_handover: false, can_compact: false, handover: { episode: "h", state: "starting" },
        } });
        return () => {};
      },
    });
    controller.setVisible(true);
    controller.observe(runtime({ lifecycle: "exited" }));
    await vi.advanceTimersByTimeAsync(119_000);
    expect(container.textContent).not.toContain(t("chat.status.exited"));
    await vi.advanceTimersByTimeAsync(6_000);
    expect(container.textContent).toContain(t("chat.status.exited"));
  });

  it("checks the handover deadline before restoring a suppressed fallback", async () => {
    vi.useFakeTimers();
    const { controller, options } = open({
      load: { hubId: "hub", target: { agentId: "agent", boxId: "box" }, fresh: async () => [] },
      fetch: async () => ({ ...TRANSCRIPT, outcome: "refused", code: "unsupported_runtime" }),
      watch: async (_, read) => {
        read({ agent_load_v1: true, agent_load: {
          can_handover: false, can_compact: false, handover: { episode: "h", state: "writing" },
        } });
        read({ agent_load_v1: true, agent_load: null });
        return () => {};
      },
    });
    controller.setVisible(true);
    await vi.advanceTimersByTimeAsync(119_999);
    expect(options.fallBack).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(options.fallBack).toHaveBeenCalledExactlyOnceWith("not_available");
  });

  it("lets the hub hold text while writing and never draws it as sent or editable", async () => {
    let clear = () => {};
    const send = vi.fn<ChatViewOptions["send"]>(async () => ({ state: "waiting" }));
    const { controller, container } = open({
      send, load: { hubId: "hub", target: { agentId: "agent", boxId: "box" } },
      watch: async (_, onLoad) => {
        clear = () => onLoad({ agent_load_v1: true, agent_load: null });
        onLoad?.({ agent_load_v1: true, agent_load: {
          can_handover: false, can_compact: false, handover: { episode: "job", state: "writing" },
        } });
        return () => {};
      },
    });
    controller.observe(working());
    controller.setVisible(true);
    await flush();
    type(container, "After the restart");
    await flush();
    controller.observe(runtime());
    await flush();
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0][3]).toBe(true);
    expect(container.textContent?.match(/After the restart/g)).toHaveLength(1);
    expect(container.querySelector(".agent-load")?.textContent).toBe("Writing a handover… 1 message is waiting for this agent.");
    expect(container.querySelector(".chat__outgoing .chat__meta")?.textContent).toBe("Waiting for the handover");
    expect(container.querySelector(".chat__row--sent, .chat__outgoing button")).toBeNull();
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    type(container, "And then this");
    await flush();
    expect(container.querySelector(".agent-load")?.textContent).toBe("Writing a handover… 2 messages are waiting for this agent.");
    expect(container.textContent?.match(/Waiting for the handover/g)).toHaveLength(2);
    clear();
    expect(container.textContent).not.toContain("Waiting for the handover");
    expect(container.textContent).not.toContain("messages are waiting");
    expect(container.querySelector(".chat__row--sent, .chat__outgoing button")).toBeNull();
  });

  it("watches the new conversation once the transcript shows it", async () => {
    const { watch, stops } = watchable();
    const fetch = vi
      .fn<ChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(TRANSCRIPT)
      .mockResolvedValueOnce({ ...TRANSCRIPT, conversation_id: "conversation-2" });
    open({ fetch, watch });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    controller?.observe(runtime({ activity: "working", turnCompletedCount: "2" }));
    await flush();
    expect(stops[0]).toHaveBeenCalledTimes(1);
    expect(watch).toHaveBeenCalledTimes(2);
  });

  it("asks only on turns and its interval where the computer cannot watch", async () => {
    const { options } = open();
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    controller?.observe(runtime({ activity: "working", revision: "9" }));
    await flush();
    expect(options.fetch).toHaveBeenCalledTimes(1);
  });
});

describe("terminal handover continuity", () => {
  const shot: PromptPicture = { id: "receipt", mediaType: "image/png", dataB64: "iVBORw0K" };
  const load = { hubId: "hub", target: { agentId: "a", boxId: "box" }, fresh: async () => [] };
  const starting = {
    agent_load_v1: true,
    agent_load: { can_handover: false, can_compact: false, handover: { episode: "change", state: "starting" } },
  } as const;
  const watch: ChatViewOptions["watch"] = async (_, read) => { read(starting); return () => {}; };
  const newKey = () => `${key}-next`;

  it("resumes the same search after a Terminal tab visit without polling while hidden", async () => {
    vi.useFakeTimers();
    const fresh = vi.fn<() => Promise<HubProbeSession[]>>(load.fresh);
    const move = vi.fn(async () => true);
    const { controller, options } = open({
      load: { ...load, fresh, terminal: { session: { session_id: "old", terminal_epoch: "epoch" }, move } },
      watch: vi.fn(watch).mockImplementationOnce(watch).mockImplementation(async () => () => {}),
    });
    controller.setVisible(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(controller.draft()?.episode).toBe("change");
    controller.setVisible(false);
    await vi.advanceTimersByTimeAsync(180_000);
    expect(fresh).toHaveBeenCalledTimes(1);
    expect(options.fetch).toHaveBeenCalledTimes(1);
    controller.setVisible(true);
    expect(controller.draft()?.episode).toBe("change");
    fresh.mockResolvedValue([{
      ready: true, conversation: true, session_id: "next", box_id: "box", presentation: { agentId: "a" },
    } as HubProbeSession]);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(move).toHaveBeenCalledTimes(1);
  });

  it("allows reconnect after two offline minutes without concluding the chat ended", async () => {
    vi.useFakeTimers();
    const fresh = vi.fn(async () => undefined);
    const searchChanged = vi.fn();
    const { controller, container } = open({
      load: { ...load, fresh, terminal: {
        session: { session_id: "old", terminal_epoch: "epoch" }, move: async () => false, searchChanged,
      } },
      watch,
    });
    controller.setVisible(true);
    controller.observe(runtime({ lifecycle: "exited" }));
    await vi.advanceTimersByTimeAsync(119_999);
    expect(controller.searching()).toBe(true);
    searchChanged.mockClear();
    await vi.advanceTimersByTimeAsync(1);
    expect(controller.searching()).toBe(false);
    expect(searchChanged).toHaveBeenCalled();
    expect(controller.draft()?.episode).toBe("change");
    expect(container.textContent).not.toContain(t("chat.status.exited"));
  });

  it("retries a refused watch immediately when the first conversation appears", async () => {
    vi.useFakeTimers();
    let show!: (page: ConversationTranscriptAnswer) => void;
    const watch = vi.fn<NonNullable<ChatViewOptions["watch"]>>(async () => { throw new Error("not ready"); });
    const { controller } = open({
      watch, fetch: () => new Promise(resolve => { show = resolve; }),
    });
    controller.setVisible(true);
    await vi.advanceTimersByTimeAsync(62_000);
    const before = watch.mock.calls.length;
    expect(before).toBeGreaterThan(4);
    watch.mockResolvedValue(() => {});
    show(TRANSCRIPT);
    await vi.advanceTimersByTimeAsync(0);
    expect(watch).toHaveBeenCalledTimes(before + 1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(watch).toHaveBeenCalledTimes(before + 1);
  });

  it("moves a queued picture, wait and timestamp in one storage write and sends once to the new target", async () => {
    saveReturnedDraft(localStorage, key, "Look", "identity_changed", [shot]);
    const old = open({
      load, watch, pictures: "offered", now: () => 123,
      send: vi.fn(async () => ({ state: "refused" as const, code: "probe_timeout" as const })),
    });
    old.controller.observe(runtime());
    type(old.container, "Look");
    await flush();
    old.controller.setVisible(true);
    await flush();
    const draft = old.controller.draft()!;
    leave(old);
    const next = open({ queueKey: newKey(), terminalEpoch: "new", pictures: "offered" });
    const store = vi.spyOn(Storage.prototype, "setItem");
    try {
      next.controller.restore(draft);
      expect(store.mock.calls.filter(([name]) => name === CHAT_QUEUE_STORAGE_KEY)).toHaveLength(1);
    } finally {
      store.mockRestore();
    }
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    expect(loadChatEntry(localStorage, newKey())).toMatchObject({
      kind: "queued", prompt: { text: "Look", queuedAtMs: 123, pictures: [shot], target: { terminalEpoch: "new" } },
    });
    expect(next.container.querySelectorAll(".chat__row--queued .chat__image--local")).toHaveLength(1);
    expect(next.container.querySelector(".chat__meta-hint")?.textContent).toBe(t("chat.queue.retrying"));
    next.controller.observe(runtime());
    next.controller.observe(runtime());
    await flush();
    expect(next.options.send).toHaveBeenCalledExactlyOnceWith("Look", { terminalEpoch: "new" }, [shot]);
    expect(old.options.send).toHaveBeenCalledTimes(1);
    expect(loadChatEntry(localStorage, newKey())).toBeUndefined();
  });

  it("takes a reply that lands after the old controller leaves but before restore", async () => {
    const delivery = heldSend();
    const old = open({ load, watch, send: delivery.send });
    old.controller.observe(runtime());
    type(old.container, "One only");
    old.controller.setVisible(true);
    const draft = old.controller.draft()!;
    leave(old);
    delivery.answer({ state: "waiting" });
    await flush();
    const next = open({ queueKey: newKey(), terminalEpoch: "new" });
    next.controller.restore(draft);
    next.controller.observe(runtime());
    await flush();
    expect(next.options.send).not.toHaveBeenCalled();
    expect(next.container.querySelector(".chat__row--queued")?.textContent).toContain("One only");
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    expect(loadChatEntry(localStorage, newKey())).toBeUndefined();
  });

  it("does not settle an identical late receipt with the first message already on screen", async () => {
    const delivery = heldSend();
    delivery.send.mockResolvedValueOnce({ state: "waiting" });
    const old = open({ load, watch, send: delivery.send });
    old.controller.observe(runtime());
    old.controller.setVisible(true);
    type(old.container, "Again");
    await flush();
    type(old.container, "Again");
    const draft = old.controller.draft()!;
    leave(old);
    const item = { role: "user" as const, text: "Message from the person\n\nAgain" };
    const entries = [item];
    const next = open({
      queueKey: newKey(), terminalEpoch: "new",
      fetch: async () => ({ ...TRANSCRIPT, entries: [...entries] }),
    });
    next.controller.restore(draft);
    next.controller.setVisible(true);
    await flush();
    delivery.answer({ state: "waiting" });
    await flush();
    expect(next.container.querySelector(".chat__outgoing .chat__row--queued")?.textContent).toContain("Again");
    entries.push(item);
    next.controller.observe(runtime());
    next.controller.observe(runtime({ turnCompletedCount: "2" }));
    await flush();
    expect(next.container.querySelector(".chat__outgoing")?.textContent).toBe("");
    expect(next.options.send).not.toHaveBeenCalled();
  });

  it.each(["waiting", "written_to_pty", "refused", "unknown"] as const)(
    "adopts a delivery in flight and settles %s only in the replacement chat", async (state) => {
      const delivery = heldSend();
      const pics = state === "waiting" ? [] : [shot];
      saveReturnedDraft(localStorage, key, "Review", "identity_changed", pics);
      const old = open({ load, watch, pictures: "offered", send: delivery.send });
      old.controller.observe(runtime());
      type(old.container, "Review");
      old.controller.setVisible(true);
      await flush();
      const draft = old.controller.draft()!;
      leave(old);
      const next = open({ queueKey: newKey(), terminalEpoch: "new", pictures: "offered" });
      next.controller.restore(draft);
      next.controller.observe(runtime());
      next.controller.setVisible(true);
      await flush();
      expect(loadChatEntry(localStorage, key)).toBeUndefined();
      expect(loadChatEntry(localStorage, newKey())).toMatchObject({
        kind: "queued", prompt: { text: "Review", interrupted: true, target: { terminalEpoch: "new" } },
      });
      expect(next.container.querySelector(".chat__outgoing")?.textContent).toContain(t("chat.queue.sending"));
      delivery.answer({ state, code: state === "refused" ? "identity_changed" : undefined });
      await flush();
      expect(delivery.send).toHaveBeenCalledTimes(1);
      expect(next.options.send).not.toHaveBeenCalled();
      expect(loadChatEntry(localStorage, key)).toBeUndefined();
      if (state === "refused" || state === "unknown") {
        expect(composer(next.container).value).toBe("Review");
        expect(next.container.querySelectorAll(".chat__pictures img")).toHaveLength(1);
        const uncertain = state === "unknown";
        expect(next.container.querySelector(".chat__note")?.textContent)
          .toBe(t(uncertain ? "chat.returned.uncertain" : "chat.returned.identityChanged"));
        expect(loadChatEntry(localStorage, newKey())).toMatchObject({
          kind: "returned", text: "Review", pictures: pics, reason: uncertain ? "uncertain" : "identity_changed",
        });
      } else {
        expect(loadChatEntry(localStorage, newKey())).toBeUndefined();
        const row = state === "waiting" ? ".chat__row--queued" : ".chat__row--sent";
        expect(next.container.querySelector(row)?.textContent).toContain("Review");
        expect(next.container.textContent?.match(/Review/g)).toHaveLength(1);
      }
    },
  );
});

describe("following a server's transcript as a stream (#2006)", () => {
  const working = () => runtime({ activity: "working", revision: "2" });
  const at = (offset: number) => ({ ...CURSOR, transcript: { offset, file: "file-1" } });
  const POSITIONED: ConversationTranscriptAnswer = { ...TRANSCRIPT, cursor: at(100) };
  const appended = (text: string, offset: number): ConversationTranscriptAnswer => ({
    outcome: "appended",
    provider: "claude",
    conversation_id: "conversation-1",
    entries: [{ role: "agent", text }],
    history_complete: false,
    cursor: at(offset),
  });

  /** A server that opens every stream; `hand` speaks on the newest one. */
  function streaming() {
    const notices: ((notice: FollowNotice) => void)[] = [];
    const stops: ReturnType<typeof vi.fn>[] = [];
    const follow = vi.fn(async (_after: unknown, onNotice: (notice: FollowNotice) => void) => {
      notices.push(onNotice);
      const stop = vi.fn();
      stops.push(stop);
      return stop;
    });
    const hand = (notice: FollowNotice) => notices[notices.length - 1](notice);
    return { follow, stops, hand };
  }

  const rows = (container: HTMLElement) =>
    [...container.querySelectorAll(".chat__row")].map((row) => row.textContent ?? "");

  it("streams from where the shown read ended and shows each answer as it arrives", async () => {
    const { follow, hand } = streaming();
    const fetch = vi.fn<ChatViewOptions["fetch"]>().mockResolvedValue(POSITIONED);
    const { container } = open({ fetch, follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    expect(follow).toHaveBeenCalledTimes(1);
    expect(follow.mock.calls[0][0]).toEqual(at(100));

    hand({ answer: { ...POSITIONED, outcome: "unchanged", entries: [] } });
    hand({ answer: appended("Reading the build log", 180) });
    hand({ answer: appended("The linker flag was missing", 260) });
    await flush();
    expect(rows(container)).toHaveLength(4);
    expect(rows(container)[3]).toContain("The linker flag was missing");
    // The stream carried them: the chat asked nothing more of the server.
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("asks for no stream from a server whose answers name no position", async () => {
    const { follow } = streaming();
    open({ fetch: vi.fn(async () => TRANSCRIPT), follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    expect(follow).not.toHaveBeenCalled();
  });

  it("reads again, rather than joining, an answer to a read the chat has since moved past", async () => {
    const { follow, hand } = streaming();
    const fetch = vi
      .fn<ChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(POSITIONED)
      // The turn moved: a whole read, which ends further on.
      .mockResolvedValueOnce({ ...TRANSCRIPT, cursor: { ...at(300), turn_completed_count: 2 } })
      .mockResolvedValueOnce(appended("After the turn", 340));
    const { container } = open({ fetch, follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    controller?.observe(runtime({ activity: "working", turnCompletedCount: "2" }));
    await flush();
    expect(fetch).toHaveBeenCalledTimes(2);

    // The stream read on from offset 100, which no longer ends what is shown.
    hand({ answer: appended("Read on from before", 180) });
    await flush();
    expect(fetch).toHaveBeenCalledTimes(3);
    expect(fetch).toHaveBeenLastCalledWith({ ...at(300), turn_completed_count: 2 });
    expect(rows(container).join("\n")).not.toContain("Read on from before");
    expect(rows(container)[rows(container).length - 1]).toContain("After the turn");
  });

  it("asks nothing on its interval while the stream answers, and keeps asking while it waits to reopen", async () => {
    vi.useFakeTimers();
    const { follow, hand } = streaming();
    const fetch = vi.fn<ChatViewOptions["fetch"]>().mockResolvedValue(POSITIONED);
    open({ fetch, follow, pollIntervalMs: 15_000 });
    controller?.observe(working());
    controller?.setVisible(true);
    await vi.advanceTimersByTimeAsync(0);
    hand({ answer: { ...POSITIONED, outcome: "unchanged", entries: [] } });
    await vi.advanceTimersByTimeAsync(45_000);
    expect(fetch).toHaveBeenCalledTimes(1);

    // The phone lost its network mid-turn: the stream ended, and until one
    // is open again the interval keeps the chat moving.
    hand("ended");
    await vi.advanceTimersByTimeAsync(15_000);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(follow.mock.calls.length).toBeGreaterThan(1);
  });

  it("lets go once the agent is idle, with one read for the turn's last answer", async () => {
    const { follow, stops } = streaming();
    const fetch = vi.fn<ChatViewOptions["fetch"]>().mockResolvedValue(POSITIONED);
    open({ fetch, follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    controller?.observe(runtime({ activity: "waiting", turnCompletedCount: "2" }));
    await flush();
    expect(stops[0]).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(follow).toHaveBeenCalledTimes(1);
  });

  it("reopens at once and reads to catch up when shown again", async () => {
    const { follow, stops } = streaming();
    const fetch = vi.fn<ChatViewOptions["fetch"]>().mockResolvedValue(POSITIONED);
    open({ fetch, follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await flush();
    controller?.setVisible(false);
    expect(stops[0]).toHaveBeenCalledTimes(1);

    controller?.setVisible(true);
    await flush();
    expect(follow).toHaveBeenCalledTimes(2);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("asks a server that cannot serve the stream for it no more", async () => {
    vi.useFakeTimers();
    const follow = vi.fn(async () => {
      throw { code: "conversation_server_update_required", message: "older" };
    });
    open({ fetch: vi.fn(async () => POSITIONED), follow });
    controller?.observe(working());
    controller?.setVisible(true);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(follow).toHaveBeenCalledTimes(1);
  });
});

describe("pictures with a prompt", () => {
  const shot: PromptPicture = { id: "shot", mediaType: "image/png", dataB64: "iVBORw0K" };
  const tray = (container: HTMLElement) => container.querySelectorAll(".chat__pictures img");

  it.each(["picture", "handover"])("explains why a picture waits until the %s goes away", async (remove) => {
    let clear!: () => void;
    const { controller, container } = open({
      pictures: "offered", load: { hubId: "hub", target: { agentId: "agent", boxId: "box" } },
      watch: async (_, read) => {
        clear = () => read({ agent_load_v1: true, agent_load: null });
        read({ agent_load_v1: true, agent_load: {
          can_handover: false, can_compact: false, handover: { episode: "job", state: "writing" },
        } });
        return () => {};
      },
    });
    controller.restore({ episode: "previous", text: "check", pictures: [shot], held: [] });
    controller.observe(runtime());
    controller.setVisible(true);
    await flush();
    const hint = container.querySelector<HTMLElement>(".chat__hint")!;
    const send = container.querySelector<HTMLButtonElement>(".chat__send")!;
    expect(send.disabled).toBe(true);
    expect(hint.textContent).toBe("Pictures can be sent once the new conversation has started.");
    expect(hint.hidden).toBe(false);
    if (remove === "picture") container.querySelector<HTMLButtonElement>(".chat__picture-remove")!.click();
    else clear();
    expect(hint.hidden).toBe(true);
    expect(send.disabled).toBe(false);
  });

  it("keeps a returned prompt warning ahead of the handover picture hint", () => {
    saveReturnedDraft(localStorage, key, "check", "identity_changed", [shot]);
    const { controller, container } = open({
      pictures: "offered", load: { hubId: "hub", target: { agentId: "agent", boxId: "box" } },
      watch: async (_, read) => {
        read({ agent_load_v1: true, agent_load: {
          can_handover: false, can_compact: false, handover: { episode: "job", state: "waiting" },
        } });
        return () => {};
      },
    });
    controller.setVisible(true);
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.identityChanged"));
    expect(container.querySelector<HTMLElement>(".chat__hint")?.hidden).toBe(true);
  });

  it("sends pictures given back with their words, and shows them until a read shows the message", async () => {
    saveReturnedDraft(localStorage, key, "look", "identity_changed", [shot]);
    const { options, container } = open({ pictures: "offered" });
    expect(container.querySelector(".chat__attach")).not.toBeNull();
    expect(tray(container)).toHaveLength(1);
    expect(composer(container).value).toBe("look");

    controller?.observe(runtime({ turnCompletedCount: "2" }));
    container.querySelector<HTMLButtonElement>(".chat__send")?.click();
    await flush();
    expect(options.send).toHaveBeenCalledWith("look", expect.anything(), [shot]);
    expect(tray(container)).toHaveLength(0);
    expect(container.querySelectorAll(".chat__row--sent .chat__image--local")).toHaveLength(1);
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  it("sends pictures alone, and keeps Send quiet with nothing to send", async () => {
    saveReturnedDraft(localStorage, key, "", "identity_changed", [shot]);
    const { options, container } = open({ pictures: "offered" });
    const send = container.querySelector<HTMLButtonElement>(".chat__send");
    expect(controller?.hasDraft()).toBe(true);
    expect(send?.disabled).toBe(false);
    container.querySelector<HTMLButtonElement>(".chat__picture-remove")?.click();
    expect(controller?.hasDraft()).toBe(false);
    expect(send?.disabled).toBe(true);
    expect(loadChatEntry(localStorage, key)).toBeUndefined();

    saveReturnedDraft(localStorage, key, "", "identity_changed", [shot]);
    leave({ container });
    const again = open({ pictures: "offered" });
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    again.container.querySelector<HTMLButtonElement>(".chat__send")?.click();
    await flush();
    expect(again.options.send).toHaveBeenCalledWith("", expect.anything(), [shot]);
    expect(options.send).not.toHaveBeenCalled();
  });

  it("keeps a queued message's pictures with it, and gives them back to edit", async () => {
    saveReturnedDraft(localStorage, key, "look", "identity_changed", [shot]);
    const { options, container } = open({ pictures: "offered" });
    controller?.observe(runtime({ activity: "working" }));
    container.querySelector<HTMLButtonElement>(".chat__send")?.click();
    await flush();
    expect(options.send).not.toHaveBeenCalled();
    expect(container.querySelectorAll(".chat__row--queued .chat__image--local")).toHaveLength(1);
    expect(loadChatEntry(localStorage, key)).toMatchObject({ kind: "queued", prompt: { pictures: [shot] } });

    const edit = [...container.querySelectorAll<HTMLButtonElement>(".chat__meta-link")].find(
      (button) => button.textContent === t("chat.queue.edit"),
    );
    edit?.click();
    expect(container.querySelector(".chat__row--queued")).toBeNull();
    expect(composer(container).value).toBe("look");
    expect(tray(container)).toHaveLength(1);
  });

  it("gives the words back, saying so, when the app opened again without the pictures", () => {
    localStorage.setItem(
      CHAT_QUEUE_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        prompts: {
          [key]: { kind: "queued", text: "look", target: { terminalEpoch: "terminal-1" }, queuedAtMs: 1, pictures: 2 },
        },
      }),
    );
    const { options, container } = open({ pictures: "offered" });
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    expect(options.send).not.toHaveBeenCalled();
    expect(composer(container).value).toBe("look");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.picturesLost"));
  });

  it("says why a pasted file was not added, and keeps saying it", async () => {
    const { container } = open({ pictures: "offered" });
    const pasted = new Event("paste", { cancelable: true });
    Object.defineProperty(pasted, "clipboardData", {
      value: { files: [new File(["not a picture"], "notes.png", { type: "image/png" })], types: ["Files"] },
    });
    composer(container).dispatchEvent(pasted);
    await vi.waitFor(() =>
      expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.pictures.problem.type")),
    );
    await flush();
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.pictures.problem.type"));
    expect(tray(container)).toHaveLength(0);
  });

  /** A paste of one file that is not a picture: made ready, then refused. */
  function pasteFile(container: HTMLElement): void {
    const pasted = new Event("paste", { cancelable: true });
    Object.defineProperty(pasted, "clipboardData", {
      value: { files: [new File(["not a picture"], "notes.png", { type: "image/png" })], types: ["Files"] },
    });
    composer(container).dispatchEvent(pasted);
  }

  it("keeps Send waiting while a picture is made ready", async () => {
    const { container } = open({ pictures: "offered" });
    const input = composer(container);
    input.value = "look";
    input.dispatchEvent(new Event("input"));
    const send = container.querySelector<HTMLButtonElement>(".chat__send");
    expect(send?.disabled).toBe(false);
    pasteFile(container);
    expect(send?.disabled).toBe(true);
    await vi.waitFor(() => expect(send?.disabled).toBe(false));
  });

  it("forgets given-back pictures once the last is taken out, and what is typed next is a new draft", () => {
    saveReturnedDraft(localStorage, key, "", "identity_changed", [shot]);
    const { container } = open({ pictures: "offered" });
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.identityChanged"));
    container.querySelector<HTMLButtonElement>(".chat__picture-remove")?.click();
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
    expect(container.querySelector(".chat__note")?.textContent).toBe("");
    const input = composer(container);
    input.value = "something new";
    input.dispatchEvent(new Event("input"));
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  it("changes nothing stored once the chat is gone, even for a picture still being made ready", async () => {
    vi.useFakeTimers();
    saveReturnedDraft(localStorage, key, "look", "identity_changed");
    const opened = open({ pictures: "offered" });
    pasteFile(opened.container);
    expect(opened.container.querySelector(".chat__picture--preparing")).not.toBeNull();
    leave(opened);
    // Sent or cleared meanwhile, by the chat opened next.
    saveReturnedDraft(localStorage, key, "", "identity_changed");
    await vi.advanceTimersByTimeAsync(0);
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  it("says both when the app closed while a message with pictures was being sent", () => {
    localStorage.setItem(
      CHAT_QUEUE_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        prompts: {
          [key]: {
            kind: "queued",
            text: "look",
            target: { terminalEpoch: "terminal-1" },
            queuedAtMs: 1,
            sending: true,
            pictures: 1,
          },
        },
      }),
    );
    const { container } = open({ pictures: "offered" });
    expect(composer(container).value).toBe("look");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.uncertainPicturesLost"));
  });

  it("shows a sent message's pictures in the conversation while this phone holds them, and names the rest", async () => {
    saveReturnedDraft(localStorage, key, "look", "identity_changed", [shot]);
    const phone = (folder: string, ...names: string[]) =>
      names.map((name) => `/Users/qa/.dure/chat-attachments/${folder}/${name}`);
    const before = { role: "user" as const, text: buildPromptWithAttachments("before", phone("phone-b", "0-image.png", "1-image.jpg")) };
    const shown = { ...TRANSCRIPT, entries: [...TRANSCRIPT.entries, before] };
    let delivered = false;
    const { container } = open({
      pictures: "offered",
      fetch: vi.fn(async () =>
        delivered
          ? { ...shown, entries: [...shown.entries, { role: "user" as const, text: buildPromptWithAttachments("look", phone("phone-a", "0-image.png")) }] }
          : shown,
      ),
      send: vi.fn(async (): Promise<AgentPromptAnswer> => {
        delivered = true;
        return { state: "written_to_pty", record_id: "r-1" };
      }),
    });
    controller?.observe(runtime());
    controller?.setVisible(true);
    await flush();
    container.querySelector<HTMLButtonElement>(".chat__send")?.click();
    await vi.waitFor(() =>
      expect(container.querySelectorAll(".chat__messages .chat__image--local")).toHaveLength(1),
    );
    expect(container.querySelector(".chat__row--sent")).toBeNull();
    // Pictures it does not hold read by their place, never by the computer's numbered name.
    const chips = [...container.querySelectorAll(".chat__messages .chat__file-name")].map((chip) => chip.textContent);
    expect(chips).toEqual([t("chat.pictures.picture", { n: 1 }), t("chat.pictures.picture", { n: 2 })]);
  });

  it("says a message given back unsure may have been written, when its pictures are gone", () => {
    localStorage.setItem(
      CHAT_QUEUE_STORAGE_KEY,
      JSON.stringify({ version: 1, prompts: { [key]: { kind: "returned", text: "look", reason: "uncertain", pictures: 1 } } }),
    );
    const { container } = open({ pictures: "offered" });
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.uncertainPicturesLost"));
  });

  it("gives words and pictures back past the computer's limit, says for how long, and sends nothing by itself (#2323)", async () => {
    vi.useFakeTimers();
    saveReturnedDraft(localStorage, key, "look", "identity_changed", [shot]);
    const send = vi.fn(
      async (): Promise<AgentPromptAnswer> => ({ state: "refused", code: "rate_limited", retry_after_ms: 190_000 }),
    );
    const first = open({ pictures: "offered", send });
    controller?.observe(runtime({ turnCompletedCount: "2" }));
    controller?.setVisible(true);
    first.container.querySelector<HTMLButtonElement>(".chat__send")?.click();
    await vi.advanceTimersByTimeAsync(0);
    const noteOf = (container: HTMLElement) => container.querySelector(".chat__note")?.textContent;
    expect(composer(first.container).value).toBe("look");
    expect(tray(first.container)).toHaveLength(1);
    expect(noteOf(first.container)).toBe(t("chat.returned.rateLimitedFor", { wait: "4 min" }));

    // Opened again, it still knows until when; once that passed, no wait is said.
    await vi.advanceTimersByTimeAsync(2 * MINUTE);
    leave(first);
    const again = open({ pictures: "offered", send });
    controller?.observe(runtime({ turnCompletedCount: "3" }));
    controller?.setVisible(true);
    expect(tray(again.container)).toHaveLength(1);
    expect(noteOf(again.container)).toBe(t("chat.returned.rateLimitedFor", { wait: "2 min" }));
    await vi.advanceTimersByTimeAsync(5 * MINUTE);
    expect(noteOf(again.container)).toBe(t("chat.returned.rateLimited"));
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("offers pictures only where the computer takes them", () => {
    const older = open({ pictures: "unavailable" });
    expect(older.container.querySelector(".chat__attach")).toBeNull();
    const pasted = new Event("paste", { cancelable: true });
    Object.defineProperty(pasted, "clipboardData", {
      value: { files: [new File(["x"], "shot.png", { type: "image/png" })], types: ["Files"] },
    });
    composer(older.container).dispatchEvent(pasted);
    expect(pasted.defaultPrevented).toBe(true);
    expect(older.container.querySelector(".chat__note")?.textContent).toBe(t("chat.pictures.unavailable"));
    leave(older);

    const server = open();
    expect(server.container.querySelector(".chat__attach")).toBeNull();
    expect(server.container.querySelector(".chat__pictures")).toBeNull();
  });
});
