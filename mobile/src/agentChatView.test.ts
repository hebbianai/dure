import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { presentTurnFailure, TURN_FAILURE_REASONS } from "@/lib/agents/chat/turnFailureReason";
import { resendIds } from "@/lib/agents/chat/unconfirmedResend";
import { cutNoticeWith, cutNoticeWithAll } from "@/test/cutNoticeFixture";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createAgentChatPage } from "./agentChatScreen";
import type { AgentLoadNotice } from "./agentLoadWire";
import { turnClock } from "./computerClock";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  type AgentChatController,
  type AgentChatViewOptions,
  createAgentChatView,
  renderAgentChatScreen,
} from "./agentChatView";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import workMessages from "../../crates/dure-app/testdata/work-message-v1.json";
import { allowRefusals } from "./allowRefusals";
import iconArrowLeftRight from "./assets/icon-arrow-left-right.svg";
import iconInfo from "./assets/icon-info.svg";
import { agentBox, keepDraft, keptDraft, putBack } from "./personalKept";
import { cloudAnswers } from "./cloudChanges";
import { t } from "./i18n";
import { ko } from "./locales/ko";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import type { AgentChatActionAnswer, AgentChatTimelineAnswer, HubProbeSession, WatchNotice } from "./ipc";

const flush = (): Promise<unknown> =>
  vi.isFakeTimers() ? vi.advanceTimersByTimeAsync(0) : new Promise((resolve) => setTimeout(resolve, 0));

/** Lets a new card stand until it takes presses, on a clock the test moves,
 * and says that `button` does. */
async function stood(button: HTMLButtonElement | undefined): Promise<void> {
  await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
  expect(button?.disabled).toBe(false);
}

/** Open a run of tools, as a tap does: its calls are listed then. */
function openRun(run: Element | null | undefined): Element | null | undefined {
  if (run instanceof HTMLDetailsElement) {
    run.open = true;
    run.dispatchEvent(new Event("toggle"));
  }
  return run;
}

/** The words of a tool run's line, its spacing as read. */
const runLine = (run: Element | null | undefined) =>
  (run?.querySelector(".chat__summary-line")?.textContent ?? "").replace(/\s+/g, " ").trim();

function timeline(overrides: Partial<AgentChatTimeline> = {}): AgentChatTimeline {
  return {
    provider_id: "claude",
    items: [
      { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
      { kind: "tool", sequence: 2, name: "Bash", state: "completed" },
      { kind: "message", sequence: 3, role: "agent", text: "Fixed." },
    ],
    older: null,
    history_complete: true,
    latest: 3,
    turn: null,
    live_text: null,
    pending: [],
    queued: [],
    ...overrides,
  };
}

const answer = (value: AgentChatTimeline): AgentChatTimelineAnswer => ({ outcome: "timeline", timeline: value });

let controller: AgentChatController | undefined;

function open(overrides: Partial<AgentChatViewOptions> = {}) {
  const options = {
    refusals: allowRefusals({ hubId: "qa-hub", agentId: "chat", terminalEpoch: "epoch-chat" }),
    cloudAnswers: cloudAnswers(localStorage, { hubId: "qa-hub", agentId: "chat" }),
    fetch: vi.fn(async () => answer(timeline())),
    act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done", delivery: "started" })),
    copyText: vi.fn(async () => true),
    openLink: vi.fn(),
    activePollMs: 60_000,
    idlePollMs: 60_000,
    actionId: () => "press-1",
    ...overrides,
  };
  controller = createAgentChatView(options);
  const container = document.createElement("div");
  document.body.append(container);
  controller.mount(container);
  controller.setVisible(true);
  return { options, container };
}

function send(container: HTMLElement, text: string): void {
  const input = container.querySelector<HTMLTextAreaElement>(".chat__input");
  if (!input) throw new Error("no composer");
  input.value = text;
  input.dispatchEvent(new Event("input"));
  container.querySelector<HTMLButtonElement>(".chat__send")?.click();
}

beforeEach(() => {
  document.body.replaceChildren();
});

afterEach(() => {
  controller?.dispose();
  controller = undefined;
  vi.useRealTimers();
});

describe("handover in the agent's own Chat", () => {
  const load = { hubId: "hub", target: { agentId: "a", boxId: "box" } };
  const offer = { can_handover: true, can_compact: true, line: { episode: "long", held_up_seconds: 5400 } };
  const writing = { ...offer, handover: { episode: "job", state: "writing" } } as const;

  it("shows the compaction row only when the Chat status is not saying it", async () => {
    let compacting = true;
    const { container } = open({
      load, works: () => compacting ? { compactingSinceMs: 1 } : undefined,
      watch: async (_, read) => {
        read({ agent_load_v1: true, agent_load: { ...offer, handover: { state: "compacting", episode: "summary" } } });
        return () => {};
      },
    });
    const line = t("common.compactingConversation");
    expect(container.querySelector(".agent-load")?.textContent).toBe(line);
    await flush();
    expect(container.querySelector(".chat__status")?.textContent).toContain(line);
    expect(container.querySelector(".agent-load:not([hidden])")).toBeNull();
    compacting = false;
    controller?.listed();
    expect(container.querySelector(".agent-load:not([hidden])")?.textContent).toBe(line);
  });

  it("shows the offer last, yields to a question and keeps progress beside it", async () => {
    let read: ((notice: AgentLoadNotice) => void) | undefined;
    let changed = () => {};
    let page = timeline();
    const { container } = open({
      load, fetch: async () => answer(page),
      watch: async (notice, onLoad) => {
        read = onLoad;
        changed = () => notice("changed");
        return () => {};
      },
    });
    await flush();
    const row = () => container.querySelector(".agent-load:not([hidden])");
    read?.({ agent_load_v1: false, agent_load: offer });
    expect(row()).toBeNull();
    read?.({ agent_load_v1: true, agent_load: offer });
    expect(row()?.textContent?.replaceAll("\u00a0", " ")).toContain("1 h 30 min");
    expect(row()?.nextElementSibling).toBe(container.querySelector(".chat__note"));
    page = timeline({ pending: [{ kind: "question", request_id: "which", questions: [] }] });
    changed();
    await flush();
    expect(row()).toBeNull();
    read?.({ agent_load_v1: true, agent_load: writing });
    expect(row()?.textContent).toBe("Writing a handover…");
    controller?.setVisible(false);
    read?.({ agent_load_v1: true, agent_load: offer });
    expect(row()).toBeNull();
  });

  it.each(["clear", "uncertain"])("replaces the Chat page once after starting ends with %s", async (end) => {
    let report!: (notice: AgentLoadNotice) => void;
    let change!: () => void;
    const fresh = vi.fn(async () => [
      { ready: true, box_id: "box", session_id: "a", agent_chat: true } as HubProbeSession,
    ]);
    let finish!: (page: AgentChatTimelineAnswer) => void;
    const fetch = vi.fn<AgentChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(answer(timeline()))
      .mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const { container } = open({
      load: { ...load, fresh }, fetch,
      watch: async (notice, onLoad) => {
        report = onLoad;
        change = () => notice("changed");
        return () => {};
      },
    });
    await flush();
    report({ agent_load_v1: true, agent_load: writing });
    report({ agent_load_v1: true, agent_load: { ...offer, handover: { state: "starting", episode: "job" } } });
    change();
    await flush();
    expect(fresh).not.toHaveBeenCalled();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Fix the build");
    report({ agent_load_v1: true, agent_load: end === "clear" ? null :
      { ...offer, handover: { state: "uncertain", episode: "job" } } });
    change();
    await flush();
    controller?.listed();
    expect(fresh).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain("Fix the build");
    finish(answer(timeline({ items: [{ kind: "message", sequence: 10, role: "agent", text: "New start" }],
      latest: 10, older: 10, history_complete: false })));
    await flush();
    expect(container.textContent).toContain("New start");
    expect(container.textContent).not.toContain("Fix the build");
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("counts the Chat queue, held rows and unmatched phone receipts once in a handover", async () => {
    let report!: (notice: AgentLoadNotice) => void;
    let change!: () => void;
    let page = timeline();
    const { container } = open({
      load, fetch: async () => answer(page),
      watch: async (notice, onLoad) => {
        report = onLoad;
        change = () => notice("changed");
        return () => {};
      },
      act: async () => ({ state: "done", delivery: "queued" }),
    });
    await flush();
    report({ agent_load_v1: true, agent_load: writing });
    send(container, "From this phone");
    await flush();
    for (const queued of [[], [{ preview: "From this phone" }]]) {
      page = timeline({ items: [{ kind: "message", sequence: 4, role: "user", held: true, text: "Earlier" }],
        queued: [{ preview: "Another message" }, ...queued] });
      change();
      await flush();
      expect(container.querySelector(".agent-load p")?.textContent)
        .toBe("Writing a handover… 3 messages are waiting for this agent.");
      expect(container.textContent?.match(/Waiting for the handover/g)).toHaveLength(3);
      expect(container.textContent?.match(/From this phone/g)).toHaveLength(1);
      expect(container.textContent).not.toContain("1 message is waiting");
    }
    report({ agent_load_v1: true, agent_load: null });
    expect(container.textContent).not.toContain("messages are waiting");
    expect(container.textContent).not.toContain("Waiting for the handover");
    expect(container.textContent).toContain(t("agentChat.queued"));
  });

  it("shows a held send once before and after it reaches the Chat queue", async () => {
    let page = timeline();
    let changed = () => {};
    const { container } = open({
      load, fetch: async () => answer(page),
      watch: async (notice, onLoad) => {
        onLoad?.({ agent_load_v1: true, agent_load: writing });
        changed = () => notice("changed");
        return () => {};
      },
      act: async () => ({ state: "done", delivery: "queued" }),
    });
    await flush();
    send(container, "Check this later");
    await flush();
    for (const queued of [[], [{ preview: "Check this later" }]]) {
      page = timeline({ queued });
      changed();
      await flush();
      expect(container.textContent?.match(/Check this later/g)).toHaveLength(1);
      expect(container.textContent?.match(/1 message is waiting for this agent\./g)).toHaveLength(1);
      expect(container.textContent).not.toContain(t("agentChat.sent.queued"));
      expect(container.querySelector(".chat__outgoing button")).toBeNull();
    }
    page = timeline({ items: [{ kind: "message", sequence: 5, role: "user", held: true, text: "Check this later" }] });
    changed();
    await flush();
    expect(container.textContent?.match(/Check this later/g)).toHaveLength(1);
    expect(container.textContent?.match(/1 message is waiting for this agent\./g)).toHaveLength(1);
    // Its sender deletes it while the agent still hands over.
    page = timeline({ items: [
      { kind: "message", sequence: 5, role: "user", held: true, text: "Check this later", client_message_id: "later" },
      { kind: "message_deleted", sequence: 6, client_message_id: "later" },
    ] });
    changed();
    await flush();
    expect(container.textContent).toContain(t("talk.deleted"));
    expect(container.textContent).not.toContain("Check this later");
    expect(container.querySelector(".agent-load p")?.textContent).toBe("Writing a handover…");
  });
});

describe("the chat of an agent that ended, for reading only (#4607)", () => {
  it("shows the conversation with its closing line and nothing that asks the agent for anything", async () => {
    const closed = document.createElement("p");
    closed.textContent = t("chat.ended");
    const onRemove = vi.fn();
    const { container, options } = open({
      closed,
      onRemove,
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
              { kind: "status", sequence: 2, state: "turn_failed", reason: "rate_limit" },
            ],
            latest: 2,
            latest_failure: { sequence: 2, user_input: "Fix the build" },
          }),
        ),
      ),
    });
    await flush();
    expect(container.textContent).toContain("Fix the build");
    expect(container.textContent).toContain(t("chat.ended"));
    expect(container.querySelector(".chat__composer")).toBeNull();
    expect(container.querySelector(".agent-chat__stop")).toBeNull();
    expect(container.querySelector(".agent-chat__card")).toBeNull();
    // Its Remove is still offered; to send the message again is not.
    const buttons = [...container.querySelectorAll<HTMLButtonElement>("button")].filter((button) => !button.hidden);
    expect(buttons.map((button) => button.textContent)).toEqual([t("agentRemove.action")]);
    buttons[0]!.click();
    expect(onRemove).toHaveBeenCalledOnce();
    expect(options.act).not.toHaveBeenCalled();
  });

  it("shows a request, which its computer sends only once the agent runs again", async () => {
    const { container } = open({
      closed: document.createElement("p"),
      fetch: vi.fn(async () =>
        answer(
          timeline({
            pending: [{ kind: "permission", request_id: "request-1", tool_name: "Bash", summary: "ls" }] as never,
          }),
        ),
      ),
    });
    await flush();
    expect(container.querySelector(".agent-chat__card")).not.toBeNull();
  });
});

describe("the chat of a chat-owned agent", () => {
  it("keeps the named compaction caption past the queue delay without a turn", async () => {
    vi.useFakeTimers();
    const { container } = open({
      fetch: async () => answer(timeline({ queued: [{ preview: "Also lint" }] })),
      agentName: "Release walkthrough",
      works: () => ({ compactingSinceMs: Date.now() }),
    });
    await flush();
    await vi.advanceTimersByTimeAsync(6_000);
    expect(container.querySelector(".chat__row--queued .chat__meta")?.textContent)
      .toBe("Release walkthrough reads it once it has compacted.");
  });

  it("keeps the timeline's working line when the listing cannot confirm progress", async () => {
    const { container } = open({
      fetch: async () => answer(timeline({ turn: { turn_id: "turn-2" } })),
      works: () => ({ progressUnconfirmed: true }),
    });
    await flush();
    const status = container.querySelector(".chat__status")!;
    expect(status.textContent).toBe(t("chat.status.working"));
    expect(status.querySelector(".dure-loader")).not.toBeNull();
  });

  it("keeps the chat-only explanation mounted until the computer stops reporting no output", async () => {
    vi.useFakeTimers();
    const now = Date.now();
    const quiet = { quietSinceMs: now - 83 * 60_000, turnClock: turnClock(now) };
    let works: typeof quiet | undefined = quiet;
    const { container } = open({
      fetch: async () => answer(timeline({ turn: { turn_id: "turn-2" } })),
      works: () => works,
    });
    await flush();
    const status = container.querySelector(".chat__status")!;
    expect(status.getAttribute("role")).toBe("status");
    const words = status.querySelector(".working-turn--quiet");
    const why = status.querySelector(".working-turn__description");
    expect(words?.textContent).toBe("No output · 1 hr 23 min");
    expect(why?.textContent).toContain("Check it on the computer.");
    expect(status.querySelector(".dure-loader, button")).toBeNull();
    quiet.turnClock.answer(now + 60_000);
    controller?.listed();
    expect(words?.textContent).toBe("No output · 1 hr 24 min");
    expect(status.querySelector(".working-turn--quiet")).toBe(words);
    expect(status.querySelector(".working-turn__description")).toBe(why);
    works = undefined;
    controller?.listed();
    expect(status.textContent).toBe(t("chat.status.working"));
  });

  it("reads the compaction clock from the live listing without a timeline change", async () => {
    const current = { compactingSinceMs: 60_000, turnClock: turnClock(180_000, () => 1) };
    let works: typeof current | undefined = current;
    const { container } = open({
      fetch: async () => answer(timeline({ turn: { turn_id: "turn-2" }, queued: [{ preview: "Also lint" }] })),
      agentName: "Ada",
      works: () => works,
    });
    await flush();
    const status = () => container.querySelector(".chat__status")?.textContent;
    expect(status()).toContain("Compacting its conversation · 2 min");
    const caption = () => container.querySelector(".chat__row--queued .chat__meta")?.textContent;
    expect(caption()).toBe("Ada reads it once it has compacted.");
    works = undefined;
    controller?.listed();
    expect(caption()).toBe(t("agentChat.queued"));
    expect(status()).toContain(t("chat.status.working"));
  });

  function openScreen(overrides: Partial<AgentChatViewOptions>, machine = "MacBook Pro", work?: () => void) {
    const { options } = open(overrides);
    const screen = renderAgentChatScreen({ title: "Ada", machine }, {
      back: vi.fn(), work, chat: (body) => controller!.mount(body),
    });
    document.body.append(screen);
    return { container: screen, options };
  }

  it.each([undefined, 79, 80, 100])("shows context in the header from 80% with a right action at %s", async (used) => {
    const work = vi.fn();
    const { container } = openScreen({
      fetch: async () => answer(timeline(used === undefined ? {} : { context_usage: { used_tokens: used, capacity_tokens: 100 } })),
    }, "MacBook Pro", work);
    await flush();
    const place = container.querySelector(".agent-chat-screen__machine")!;
    expect(place.textContent).toBe(used && used >= 80 ? `MacBook Pro · Context: ${used}% used` : "MacBook Pro");
    expect(place.childElementCount).toBe(used && used >= 80 ? 1 : 0);
    expect(place.querySelector("button, a")).toBeNull();
    expect(container.querySelector(".agent-chat__context, .toast")).toBeNull();
    container.querySelector<HTMLButtonElement>(".session__icons button")!.click();
    expect(work).toHaveBeenCalledOnce();
  });

  it("keeps a long computer name and the whole warning when the header mounts again", async () => {
    const machine = "MacBook Pro in the studio";
    const { container } = openScreen({
      fetch: async () => answer(timeline({ context_usage: { used_tokens: 85, capacity_tokens: 100 } })),
    }, machine);
    await flush();
    const another = renderAgentChatScreen({ title: "Ada", machine }, { back: vi.fn(), chat: (body) => controller!.mount(body) });
    expect(another.querySelector(".agent-chat-screen__machine")?.textContent).toBe(`${machine} · Context: 85% used`);
    expect(container.querySelector(".session__chat")?.childElementCount).toBe(0);
  });

  it("keeps the header with its warning when the page is shown again, and moves the warning to a new one", async () => {
    open({ fetch: async () => answer(timeline({ context_usage: { used_tokens: 85, capacity_tokens: 100 } })) });
    const page = createAgentChatPage((body) => controller!.mount(body));
    const show = (machine: string) => page.show({ title: "Ada", machine }, { back: vi.fn() });
    const screen = show("MacBook Pro");
    document.body.append(screen);
    await flush();
    const header = screen.querySelector("header");
    const place = () => screen.querySelector(".agent-chat-screen__machine")?.textContent;
    expect(place()).toBe("MacBook Pro · Context: 85% used");
    show("MacBook Pro");
    expect(screen.querySelector("header")).toBe(header);
    expect(place()).toBe("MacBook Pro · Context: 85% used");
    show("Studio");
    expect(screen.querySelectorAll("header")).toHaveLength(1);
    expect(place()).toBe("Studio · Context: 85% used");
  });

  it("keeps the same field, Send and draft when the header shows context", async () => {
    vi.useFakeTimers();
    const styles = document.body.appendChild(document.createElement("style"));
    styles.textContent = ["chatView.css", "agentChatView.css"]
      .map((name) => readFileSync(join(import.meta.dirname, name), "utf8")).join("\n");
    let used = 124000;
    const { container, options } = openScreen({
      idlePollMs: 100,
      fetch: async () => answer(timeline({ context_usage: { used_tokens: used, capacity_tokens: 200000 } })),
    });
    await flush();
    const place = () => container.querySelector(".agent-chat-screen__machine")?.textContent;
    const input = container.querySelector("textarea")!;
    const draft = "Look at this:\nline two\nline three";
    input.value = draft;
    input.dispatchEvent(new Event("input"));
    input.focus();
    input.setSelectionRange(4, 8);
    const sizes = () => [input, container.querySelector(".chat__send")!].map((node) => {
      const { flex, width, height, minWidth, minHeight, maxHeight } = getComputedStyle(node);
      return { flex, width, height, minWidth, minHeight, maxHeight };
    });
    const before = sizes();
    expect(place()).toBe("MacBook Pro");
    used = 170000;
    await vi.advanceTimersByTimeAsync(100);
    expect(place()).toBe("MacBook Pro · Context: 85% used");
    expect(sizes()).toEqual(before);
    expect(before[1]).toMatchObject({ width: "32px", height: "32px" });
    expect(options.act).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    expect([input.selectionStart, input.selectionEnd]).toEqual([4, 8]);
    container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    expect(options.act).toHaveBeenCalledWith({ kind: "send", actionId: "press-1", text: draft });
    used = 24000;
    await vi.advanceTimersByTimeAsync(150);
    expect(place()).toBe("MacBook Pro");
    expect(container.querySelector(".toast")).toBeNull();
  });

  it("keeps context and Stop usable through a dropped read, then clears the header on fallback", async () => {
    vi.useFakeTimers();
    const report = timeline({ turn: { turn_id: "turn-7" }, context_usage: { used_tokens: 85, capacity_tokens: 100 } });
    const { container, options } = openScreen({ activePollMs: 100, fetch: vi.fn()
      .mockResolvedValueOnce(answer(report)).mockRejectedValueOnce(new Error("lost connection"))
      .mockRejectedValueOnce({ code: "agent_chat_desktop_outdated", message: "old" }) });
    await flush();
    const place = container.querySelector(".agent-chat-screen__machine")!;
    const stop = container.querySelector<HTMLButtonElement>(".agent-chat__stop")!;
    expect(stop.hidden).toBe(false);
    expect(place.textContent).toBe("MacBook Pro · Context: 85% used");
    await vi.advanceTimersByTimeAsync(100);
    expect(place.textContent).toBe("MacBook Pro · Context: 85% used");
    expect(stop.hidden).toBe(false);
    stop.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith({ kind: "interrupt", actionId: "press-1", turnId: "turn-7" });
    await vi.advanceTimersByTimeAsync(100);
    expect(place.textContent).toBe("MacBook Pro");
  });

  it("clears header context when the next answer has no reading or requires fallback", async () => {
    vi.useFakeTimers();
    const report = timeline({ context_usage: { used_tokens: 85, capacity_tokens: 100 } });
    const { container } = openScreen({ idlePollMs: 100, fetch: vi.fn()
      .mockResolvedValueOnce(answer(report)).mockResolvedValueOnce(answer(timeline()))
      .mockResolvedValueOnce(answer(report)).mockRejectedValueOnce({ code: "conversation_version_unsupported", message: "new" }) });
    await flush();
    for (let i = 0; i < 2; i++) {
      const place = container.querySelector(".agent-chat-screen__machine")!;
      expect(place.textContent).toBe("MacBook Pro · Context: 85% used");
      await vi.advanceTimersByTimeAsync(100);
      expect(place.textContent).toBe("MacBook Pro");
      await vi.advanceTimersByTimeAsync(100);
    }
  });

  it("draws messages and a tool by name and state", async () => {
    const { container } = open();
    await flush();
    const text = container.textContent ?? "";
    expect(text).toContain("Fix the build");
    expect(text).toContain("Fixed.");
    const tool = container.querySelector(".chat__tools");
    expect(runLine(tool)).toBe("Bash");
    // Its calls are listed once it is opened.
    expect(tool?.querySelector(".chat__tools-call")).toBeNull();
    expect(openRun(tool)?.querySelector(".chat__tools-call")?.textContent).toBe(
      `Bash${t("chat.tools.state.completed")}`,
    );
    expect(container.querySelector<HTMLButtonElement>(".agent-chat__stop")?.hidden).toBe(true);
  });

  it("draws consecutive tools as one run between the messages", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
              { kind: "tool", sequence: 2, name: "Read", state: "completed" },
              { kind: "tool", sequence: 3, name: "Read", state: "completed" },
              { kind: "tool", sequence: 4, name: "Bash", state: "failed" },
              { kind: "message", sequence: 5, role: "agent", text: "Looking." },
              { kind: "tool", sequence: 6, name: "Edit", state: "completed" },
              { kind: "message", sequence: 7, role: "agent", text: "Fixed." },
            ],
            latest: 7,
          }),
        ),
      ),
    });
    await flush();
    const runs = [...container.querySelectorAll(".chat__tools")];
    expect(runs).toHaveLength(2);
    expect(runLine(runs[0])).toBe(
      `${t("chat.tools.read.other", { n: 2 })} · ${t("chat.tools.run.one")} · ${t("chat.tools.failed.one")}`,
    );
    expect([...(openRun(runs[0])?.querySelectorAll(".chat__tools-call") ?? [])].map((call) => call.textContent)).toEqual([
      `Read${t("chat.tools.state.completed")}`,
      `Read${t("chat.tools.state.completed")}`,
      `Bash${t("chat.tools.state.failed")}`,
    ]);
    expect(runLine(runs[1])).toBe("Edit");
    // In order: the person's message, a run, the agent's, a run, the agent's.
    const order = [...container.querySelectorAll(".chat__row, .chat__tools")].map((node) =>
      node.classList.contains("chat__tools") ? "tools" : (node.textContent ?? "").trim(),
    );
    expect(order).toEqual(["Fix the build", "tools", "Looking.", "tools", "Fixed."]);
  });

  it("draws a compaction as one quiet line that opens onto its summary", async () => {
    const at = new Date(2026, 11, 14, 9, 5).getTime();
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
              { kind: "message", sequence: 2, role: "user", text: "/compact keep the tests", client_message_id: "c" },
              {
                kind: "conversation_summary",
                sequence: 2,
                text: "Summary:\n- Fix the `menu`",
                command: "/compact keep the tests",
                client_message_id: "c",
                at_ms: at,
              },
              { kind: "conversation_summary", sequence: 3, text: "Kept going", automatic: true },
              { kind: "conversation_summary", sequence: 4, command: "/compact" },
            ],
          }),
        ),
      ),
    });
    await flush();
    const rows = [...container.querySelectorAll<HTMLElement>(".chat__summary")];
    expect(rows.map((row) => row.tagName)).toEqual(["DETAILS", "DETAILS", "P"]);
    const [typed, automatic, bare] = rows;
    const line = typed?.querySelector("summary");
    expect(line?.textContent).toContain(t("chat.summary.label"));
    expect(line?.textContent).toContain(t("chat.summary.typed"));
    expect(line?.querySelector("time")?.dateTime).toBe(new Date(at).toISOString());
    // Folded: the summary is behind the line, below the command that said
    // more than its name, and read as Markdown.
    expect(typed?.hasAttribute("open")).toBe(false);
    expect(typed?.querySelector(".chat__summary-command")?.textContent).toBe("/compact keep the tests");
    expect(typed?.querySelector(".chat__inline-code")?.textContent).toBe("menu");
    expect(automatic?.querySelector("summary")?.textContent).toBe(t("chat.summary.automatic") + "\u00a0");
    expect(automatic?.querySelector(".chat__summary-command")).toBeNull();
    // Nothing to open: no summary, and a command that is just its name.
    expect(bare?.textContent).toBe(`${t("chat.summary.label")}\u00a0· ${t("chat.summary.typed")}`);
    expect(container.querySelectorAll(".chat__row--user")).toHaveLength(1);
  });

  it("says which hooks don't run, in one sentence that opens onto them (#2614)", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              {
                kind: "skipped_hooks",
                sequence: 3,
                count: 3,
                hooks: [
                  { event: "Stop", source: "project", reason: "new" },
                  { event: "SessionStart", source: "somewhere", reason: "changed" },
                ],
              },
            ],
          }),
        ),
      ),
    });
    await flush();
    const row = container.querySelector<HTMLElement>("details[data-skipped-hooks]");
    expect(row?.querySelector("summary")?.textContent?.trim()).toBe(t("chat.skippedHooks.other", { count: 3 }));
    const hook = (event: string, source: string, reason: string) =>
      t("chat.skippedHooks.hook", {
        event,
        source: t(`chat.skippedHooks.source.${source}`),
        reason: t(`chat.skippedHooks.reason.${reason}`),
      });
    expect([...(row?.querySelectorAll("li") ?? [])].map((item) => item.textContent)).toEqual([
      hook("Stop", "project", "new"),
      hook("SessionStart", "other", "changed"),
      t("chat.skippedHooks.more", { count: 1 }),
    ]);
    // It is no conversation yet, and nobody said it.
    expect(container.textContent).toContain(t("chat.empty"));
    expect(container.querySelectorAll(".chat__row--user")).toHaveLength(0);
  });

  it("shows a message sent in Work as the person's words and files, never Dure's instructions (#3559)", async () => {
    const [direct] = workMessages.messages;
    const withFiles = workMessages.messages.find((message) => message.files.length === 2);
    if (!withFiles) throw new Error("no work message with files");
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              // A name that begins with a number is the name it was sent by.
              { kind: "message", sequence: 1, role: "user", text: withFiles.prompt.replace("plan.png", "0-plan.png").replace("notes 1.md", "1-notes.md") },
              { kind: "message", sequence: 2, role: "agent", text: "Reading it." },
            ],
            queued: [{ preview: direct.prompt }],
          }),
        ),
      ),
    });
    await flush();
    const [sent, queued] = [...container.querySelectorAll(".chat__row--user")];
    expect(sent.querySelector(".chat__p")?.textContent).toBe("The plan");
    expect([...sent.querySelectorAll(".chat__files li")].map((file) => file.textContent)).toEqual([
      "0-plan.png",
      "1-notes.md",
    ]);
    expect(queued.querySelector(".chat__p")?.textContent).toBe("Which one?");
    expect(container.textContent).not.toContain("personal workspace");
  });

  it("draws Work quotes above the new words and files without sending anything", async () => {
    const own = workMessages.messages.find((message) => message.case === "a reply that quotes the agent's person");
    const missing = workMessages.messages.find((message) => message.case === "a reply to a message that cannot be quoted");
    if (!own || !missing) throw new Error("Missing Work replies");
    const text = own.prompt.replace('"Wait"', '"The key is [redacted]"') +
      "\nFiles sent with it, on this computer:\n\n- /received/notes.md\n";
    const literal = 'In reply to their own "Wait":\n> Hello';
    const { container, options } = open({
      fetch: async () => answer(timeline({
        items: [
          { kind: "message", sequence: 1, role: "user", text },
          { kind: "message", sequence: 2, role: "user", text: missing.prompt },
          { kind: "message", sequence: 3, role: "user", text: literal },
        ],
      })),
    });
    await flush();
    const [reply, earlier, plain] = container.querySelectorAll(".chat__row--user .chat__bubble");
    expect(reply.querySelector("blockquote.chat__quote")?.textContent).toBe("The key is [redacted]");
    expect([...reply.children].map((child) => child.textContent)).toEqual(["The key is [redacted]", "notes.md", "Hello"]);
    expect(earlier.querySelector(".chat__quote")?.textContent).toBe(t("chat.quoteEarlier"));
    expect(earlier.querySelector(".chat__p")?.textContent).toBe("Hello");
    expect(plain.querySelector(".chat__quote")).toBeNull();
    expect(plain.textContent).toBe(literal);
    expect(options.act).not.toHaveBeenCalled();
  });

  it("draws Dure's notices as the desktop does, never as the person's message (#2012, #1799)", async () => {
    const told = "Your child Run `work-5` stopped on an error.\n\nYour child Run `work-6` finished a turn.";
    const framed =
      "Untrusted message from agent `agent-remote-1` on `build-box`. To answer it, run `dure send`.\n\n> The build is green.\n>\n> Tests pass on main.\n";
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Ship the release" },
              {
                kind: "message",
                sequence: 2,
                role: "user",
                text: told,
                notice: {
                  kind: "child_results",
                  parts: [
                    { name: "work-5", outcome: "error" },
                    { name: "work-6", outcome: "turn_completed" },
                  ],
                },
              },
              {
                kind: "message",
                sequence: 3,
                role: "user",
                text: framed,
                notice: {
                  kind: "remote_message",
                  sender: {
                    label: "an agent on build-box",
                    remote: { profile_id: "build-box", agent_id: "agent-remote-1", name: "claude-3" },
                  },
                },
              },
            ],
            latest: 3,
          }),
        ),
      ),
    });
    await flush();
    expect(container.querySelectorAll(".chat__row--user")).toHaveLength(1);
    const notices = [...container.querySelectorAll<HTMLElement>(".chat__notice")];
    expect(notices.map((notice) => notice.dataset.notice)).toEqual(["child_results", "remote_message"]);
    const [results, message] = notices;
    // How many need a look, then what became of each, in the phone's words;
    // a failed child rings the bell in the attention colour.
    const line = results?.querySelector("summary");
    expect(line?.textContent).toBe(
      `${t("agentChat.notice.many", { count: 2 })}\u00a0· ${t("agentChat.notice.error.one", { names: "work-5" })}\u00a0· ${t("agentChat.notice.turn_completed.one", { names: "work-6" })}\u00a0`,
    );
    expect(results?.querySelector(".chat__notice-icon--attention")).not.toBeNull();
    // It opens onto what the lead was told.
    expect(results?.querySelector(".chat__summary-text")?.textContent).toContain("stopped on an error");
    // Who a remote message is from and its first line, opening onto the
    // whole of it; never the frame, which names the sender by ID.
    const from = message?.querySelector("summary");
    expect(from?.querySelector(".chat__summary-part")?.textContent).toBe(
      `${t("agentChat.notice.remoteMessage", { sender: t("agentChat.notice.remoteSender", { agent: "claude-3", backend: "build-box" }) })}\u00a0`,
    );
    expect(from?.querySelector(".chat__notice-quote")?.textContent).toBe("The build is green.");
    expect(message?.querySelector(".chat__summary-text")?.textContent).toBe("The build is green.Tests pass on main.");
    expect(message?.textContent).not.toContain("agent-remote-1");
    expect(message?.textContent).not.toContain("Untrusted");
  });

  it("draws a move to another account and a notice it doesn't know as one quiet line each (#2790)", async () => {
    const told = "Your previous turn stopped at a usage limit. Continue where you left off.";
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              {
                kind: "message",
                sequence: 1,
                role: "user",
                text: told,
                notice: {
                  kind: "account_move",
                  stopped_by: "usage_limit",
                  summary: "Moved to another account after a usage limit. The agent continues.",
                },
              },
              {
                kind: "message",
                sequence: 2,
                role: "user",
                text: "Later.",
                notice: { kind: "a_later_kind", summary: "Something a later Dure says." },
              },
            ],
            latest: 2,
          }),
        ),
      ),
    });
    await flush();
    expect(container.querySelectorAll(".chat__row--user")).toHaveLength(0);
    const notices = [...container.querySelectorAll<HTMLElement>(".chat__notice")];
    expect(notices.map((notice) => notice.dataset.notice)).toEqual(["account_move", "other"]);
    const [moved, later] = notices;
    expect(moved?.querySelector(".chat__summary-part")?.textContent).toBe(
      `${t("agentChat.notice.accountMove.limit")}\u00a0`,
    );
    // It opens onto what the agent was told.
    expect(moved?.querySelector(".chat__summary-text")?.textContent).toContain("Continue where you left off.");
    expect(later?.querySelector(".chat__summary-part")?.textContent).toBe("Something a later Dure says.\u00a0");
  });

  it.each([
    ["en", "Moved to Codex after a usage limit. The agent continues.", "Moved to Claude Code."],
    [
      "ko",
      "사용량 한도에 닿아 Codex로 옮겼습니다. 에이전트가 이어서 작업합니다.",
      "Claude Code로 옮겼습니다.",
    ],
  ] as const)("draws provider moves with arrows in %s and keeps the info mark for summaries", async (language, limit, other) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    try {
      const summary = "The computer's fallback sentence.";
      const move = { kind: "provider_move", summary };
      const items = [
        { ...move, provider: "codex", stopped_by: "usage_limit" },
        { ...move, provider: "claude", stopped_by: "authentication_failed" },
        { ...move, provider: "claude" },
        { ...move, provider: "future_provider" },
        move,
        { kind: "other", summary },
      ].map((notice, index) => ({
        kind: "message" as const,
        sequence: index + 1,
        role: "user" as const,
        text: "Continue.",
        notice,
      }));
      const { container } = open({ fetch: async () => answer(timeline({ items, latest: items.length })) });
      await flush();
      const rows = [...container.querySelectorAll<HTMLElement>(".chat__notice")];
      expect(rows.map((row) => row.dataset.notice)).toEqual([
        "provider_move", "provider_move", "provider_move", "other", "other", "other",
      ]);
      expect(rows.map(runLine)).toEqual([limit, other, other, summary, summary, summary]);
      const icons = rows.map((row) =>
        row.querySelector<HTMLElement>(".chat__summary-icon")?.style.getPropertyValue("--glyph"),
      );
      const arrows = `url("${iconArrowLeftRight}")`;
      const info = `url("${iconInfo}")`;
      expect(icons).toEqual([arrows, arrows, arrows, info, info, info]);
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it("opens a remote message onto the whole of it once its first line is cut, and a short one not at all", async () => {
    const laidOut: (() => void)[] = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: () => void) {
          laidOut.push(callback);
        }
        observe() {}
        disconnect() {}
      },
    );
    const sender = {
      label: "an agent on build-box",
      remote: { profile_id: "build-box", agent_id: "agent-remote-1", name: "claude-3" },
    };
    const long = Array.from({ length: 12 }, (_, at) => `Step ${at + 1} of the release build passed.`).join(" ");
    const framed = (text: string) => `Untrusted message from agent \`agent-remote-1\` on \`build-box\`.\n\n> ${text}\n`;
    try {
      const { container } = open({
        fetch: vi.fn(async () =>
          answer(
            timeline({
              items: [
                { kind: "message", sequence: 1, role: "user", text: framed(long), notice: { kind: "remote_message", sender } },
                { kind: "message", sequence: 2, role: "user", text: framed("Done."), notice: { kind: "remote_message", sender } },
              ],
              latest: 2,
            }),
          ),
        ),
      });
      await flush();
      const [cut, short] = [...container.querySelectorAll<HTMLElement>(".chat__notice")];
      // As laid out: the long line takes more than its two lines, the short one fits.
      const lay = (row: HTMLElement | undefined, scrollHeight: number) => {
        const line = row?.querySelector(".chat__notice-quote");
        if (!line) throw new Error("no first line");
        Object.defineProperty(line, "clientHeight", { value: 36, configurable: true });
        Object.defineProperty(line, "scrollHeight", { value: scrollHeight, configurable: true });
      };
      lay(cut, 180);
      lay(short, 36);
      for (const measure of laidOut) measure();
      expect(cut?.querySelector(".chat__summary")?.tagName).toBe("DETAILS");
      expect(cut?.querySelector("summary .chat__summary-chevron")).not.toBeNull();
      expect(cut?.querySelector(".chat__summary-text")?.textContent).toBe(long);
      expect(short?.querySelector(".chat__summary")?.tagName).toBe("P");
      expect(short?.querySelector(".chat__summary-chevron")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("names a relayed sender by its label, quoted, and a lone line as just the line", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              {
                kind: "message",
                sequence: 1,
                role: "user",
                text: "Untrusted message relayed from `gpu-box`.\n\n> Done.\n",
                notice: { kind: "remote_message", sender: { label: "an agent on gpu-box, via a linked computer" } },
              },
            ],
            latest: 1,
          }),
        ),
      ),
    });
    await flush();
    const row = container.querySelector<HTMLElement>(".chat__notice .chat__summary");
    expect(row?.tagName).toBe("P");
    expect(row?.querySelector(".chat__summary-part")?.textContent).toBe(
      t("agentChat.notice.remoteMessage", {
        sender: t("agentChat.notice.labelSender", { label: "an agent on gpu-box, via a linked computer" }),
      }),
    );
    expect(row?.querySelector(".chat__notice-quote")?.textContent).toBe("Done.");
  });

  it("keeps a notice the agent has not taken up queued in place, and marks one the computer cut", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              {
                kind: "message",
                sequence: 1,
                role: "user",
                text: "Untrusted message from agent `a` on `build-box`.\n\n> Long log\n>\n> line 2",
                truncated: true,
                held: true,
                client_message_id: "notice-1",
                notice: {
                  kind: "remote_message",
                  sender: {
                    label: "an agent on build-box",
                    remote: { profile_id: "build-box", agent_id: "agent-remote-1" },
                  },
                },
              },
            ],
            latest: 1,
            turn: { turn_id: "turn-1", held: true },
          }),
        ),
      ),
    });
    await flush();
    const notice = container.querySelector<HTMLElement>(".chat__notice");
    expect(notice?.classList.contains("chat__row--queued")).toBe(true);
    expect(notice?.querySelector(":scope > .chat__meta")?.textContent).toBe(t("agentChat.held"));
    // A nameless sender by its short ID, and what was cut says so.
    expect(notice?.querySelector(".chat__summary-part")?.textContent).toContain(
      t("agentChat.notice.remoteSender", { agent: "agent-remote-1", backend: "build-box" }),
    );
    expect(notice?.querySelector(".chat__summary-text .chat__truncated")?.textContent).toBe(t("chat.truncated"));
  });

  it("shows a message whose notice it can't read as the message, as a phone before notices did", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "3 polls closed", notice: { kind: "poll_results" } },
              {
                kind: "message",
                sequence: 2,
                role: "user",
                text: "From someone",
                notice: { kind: "remote_message", sender: { label: "x".repeat(257) } },
              },
            ],
            latest: 2,
          }),
        ),
      ),
    });
    await flush();
    expect(container.querySelector(".chat__notice")).toBeNull();
    expect([...container.querySelectorAll(".chat__row--user")].map((row) => row.textContent)).toEqual([
      "3 polls closed",
      "From someone",
    ]);
  });

  it("marks a person's queued preview only at the computer's 512-character limit", async () => {
    const queued = [511, 512].map((n) => ({ preview: "🙂".repeat(n) }));
    const { container } = open({ fetch: async () => answer(timeline({ queued })) });
    await flush();
    const rows = [...container.querySelectorAll(".chat__row--user.chat__row--queued")];
    expect(rows.map((row) => row.querySelector(".chat__truncated")?.textContent)).toEqual([undefined, t("chat.inbox.truncated")]);
  });

  it("shows a queued remote message as a queued notice, not as the person's own queued input (#2340)", async () => {
    const sender = {
      label: "claude-3 on build-box",
      remote: { profile_id: "build-box", agent_id: "agent-3", name: "claude-3" },
    };
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            turn: { turn_id: "turn-1" },
            queued: [
              { preview: "run the tests" },
              {
                preview:
                  'Message from claude-3 on build-box.\n\n> The build is green.\n\nAnswer only when needed.',
                notice: { kind: "remote_message", sender },
              },
              { preview: "fallback queued", notice: { kind: "a_later_kind" } },
            ],
            latest: 1,
          }),
        ),
      ),
    });
    await flush();

    // Person's own queued message + unreadable queued notice render as user rows.
    const userQueued = [...container.querySelectorAll(".chat__row--user.chat__row--queued")];
    expect(userQueued.map((row) => row.querySelector(".chat__bubble")?.textContent)).toEqual([
      "run the tests",
      "fallback queued",
    ]);

    // Queued remote message renders as a queued notice (not a user bubble, not editable).
    const notice = container.querySelector<HTMLElement>('.chat__notice[data-queued-notice="remote_message"]');
    expect(notice).not.toBeNull();
    expect(notice?.classList.contains("chat__row--queued")).toBe(true);
    expect(notice?.classList.contains("chat__row--user")).toBe(false);
    expect(notice?.querySelector(".chat__summary-part")?.textContent).toContain(
      t("agentChat.notice.remoteMessage", {
        sender: t("agentChat.notice.remoteSender", { agent: "claude-3", backend: "build-box" }),
      }),
    );
    expect(notice?.querySelector(".chat__notice-quote")?.textContent).toBe("The build is green.");
    expect(notice?.querySelector(":scope > .chat__meta")?.textContent).toBe(t("agentChat.queued"));
    expect(notice?.querySelector("button")).toBeNull();
  });

  it("keeps what a queued message waits for when its first line turns out cut (#2340)", async () => {
    let measure = () => {};
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) {
        measure = callback;
      }
      observe() {}
      disconnect() {}
    });
    const sender = { label: "claude-3", remote: { profile_id: "build-box", agent_id: "agent-3", name: "claude-3" } };
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(timeline({ queued: [{ preview: `From claude-3.\n\n> ${"long ".repeat(200)}`.slice(0, 512), notice: { kind: "remote_message", sender } }] })),
      ),
    });
    await flush();
    const line = container.querySelector<HTMLElement>(".chat__notice-quote");
    Object.defineProperties(line, { clientHeight: { value: 40 }, scrollHeight: { value: 200 } });
    measure();
    const notice = container.querySelector(".chat__notice");
    vi.unstubAllGlobals();
    // It opens onto the message, which the computer cut, and still says when it goes.
    expect(notice?.querySelector("details .chat__truncated")?.textContent).toBe(t("chat.truncated"));
    expect(notice?.querySelector(":scope > .chat__meta")?.textContent).toBe(t("agentChat.queued"));
  });

  it("keeps an opened summary open as older rows come in, and dates one from weeks ago", async () => {
    const weeksAgo = new Date(2026, 9, 1, 9, 5).getTime();
    const fetch = vi.fn(async (before?: number) =>
      before === undefined
        ? answer(
            timeline({
              items: [{ kind: "conversation_summary", sequence: 5, text: "Summary", at_ms: weeksAgo }],
              older: 5,
              history_complete: false,
            }),
          )
        : answer(timeline({ items: [{ kind: "message", sequence: 2, role: "user", text: "Oldest" }], older: null })),
    );
    const { container } = open({ fetch });
    await flush();
    const summary = () => container.querySelector<HTMLDetailsElement>("details.chat__summary");
    // Its last part also holds the chevron, after a no-break space.
    expect(summary()?.querySelector("time")?.textContent?.trim()).toBe(
      new Intl.DateTimeFormat("en", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).format(weeksAgo),
    );
    summary()!.open = true;
    summary()!.dispatchEvent(new Event("toggle"));
    container.querySelector<HTMLButtonElement>(".agent-chat__older")?.click();
    await flush();
    expect(container.textContent).toContain("Oldest");
    expect(summary()?.open).toBe(true);
  });

  it("draws a tool that finished again alone and keeps the rows before it", async () => {
    const running = timeline({
      items: [
        { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
        { kind: "tool", sequence: 2, name: "Bash", state: "running" },
      ],
      latest: 2,
      turn: { turn_id: "turn-1" },
    });
    const fetch = vi
      .fn<AgentChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(answer(running))
      .mockResolvedValueOnce(
        answer(
          timeline({
            items: [
              { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
              { kind: "tool", sequence: 2, name: "Bash", state: "completed" },
              { kind: "message", sequence: 3, role: "agent", text: "Fixed." },
            ],
          }),
        ),
      );
    const { watch, notify } = watchable();
    const { container } = open({ fetch, watch });
    await flush();
    const message = container.querySelector(".chat__row");
    const tool = container.querySelector(".chat__tools");
    expect(tool?.querySelector(".chat__tools-live")).not.toBeNull();
    expect(runLine(tool)).toBe(`Bash · ${t("chat.tools.state.running")}`);

    notify[0]?.("changed");
    await flush();
    expect(container.querySelector(".chat__row")).toBe(message);
    const finished = container.querySelector(".chat__tools");
    expect(finished).not.toBe(tool);
    expect(openRun(finished)?.querySelector(".chat__tools-call")?.textContent).toBe(
      `Bash${t("chat.tools.state.completed")}`,
    );
    expect(container.querySelectorAll(".chat__row")[1]?.textContent).toContain("Fixed.");
  });

  it("updates a held prompt on the live listing alone, without claiming a response", async () => {
    let compacting = false;
    const { container } = open({
      fetch: async () => answer(timeline({
        items: [{ kind: "message", sequence: 1, role: "user", text: "Run lint", held: true }],
        turn: { turn_id: "turn-1", held: true },
      })),
      works: () => compacting ? { compactingSinceMs: 1 } : undefined,
    });
    await flush();
    const hint = () => container.querySelector(".chat__row--queued .chat__meta")?.textContent;
    expect(hint()).toBe(t("agentChat.held"));
    compacting = true;
    controller?.listed();
    expect(hint()).toBe(t("chat.sentWhileCompacting"));
    compacting = false;
    controller?.listed();
    expect(hint()).toBe(t("agentChat.held"));
    expect(container.querySelector(".chat__status")?.textContent).toBe("");
  });

  it("shows a message the agent has not taken up as queued, in place, until it does", async () => {
    const items = (held: boolean): AgentChatTimeline["items"] => [
      { kind: "message", sequence: 1, role: "user", text: "Fix the build", held },
      { kind: "message", sequence: 2, role: "user", text: "Also run lint", held },
    ];
    const fetch = vi
      .fn<AgentChatViewOptions["fetch"]>()
      .mockResolvedValueOnce(answer(timeline({ items: items(true), latest: 2, turn: { turn_id: "turn-1", held: true } })))
      .mockResolvedValueOnce(answer(timeline({ items: items(false), latest: 3, turn: { turn_id: "turn-1" } })));
    const { watch, notify } = watchable();
    const { container } = open({ fetch, watch });
    await flush();
    const drawn = () =>
      [...container.querySelectorAll(".chat__row")].map((row) => ({
        queued: row.classList.contains("chat__row--queued"),
        meta: row.querySelector(".chat__meta")?.textContent ?? null,
      }));
    const status = () => container.querySelector(".chat__status")?.textContent ?? "";
    expect(drawn()).toEqual([
      { queued: true, meta: t("agentChat.held") },
      { queued: true, meta: t("agentChat.held") },
    ]);
    // In the conversation, not below it with the messages that wait for the turn to end.
    expect(container.querySelector(".chat__outgoing")?.children).toHaveLength(0);
    // Nothing claims a response before the agent takes the turn's message up.
    expect(status()).not.toContain(t("chat.status.working"));
    expect(container.querySelector<HTMLButtonElement>(".agent-chat__stop")?.hidden).toBe(false);

    notify[0]?.("changed");
    await flush();
    expect(drawn()).toEqual([
      { queued: false, meta: null },
      { queued: false, meta: null },
    ]);
    expect(status()).toContain(t("chat.status.working"));
  });

  it("copies a code block from the agent's answer and from its live text", async () => {
    const { container, options } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [{ kind: "message", sequence: 1, role: "agent", text: "Done:\n\n```\ncargo test\n```" }],
            turn: { turn_id: "turn-7" },
            live_text: "Next:\n\n```\ncargo clippy -- -D warnings\n```",
          }),
        ),
      ),
    });
    await flush();
    const buttons = container.querySelectorAll<HTMLButtonElement>(".chat__code-copy");
    expect(buttons).toHaveLength(2);
    for (const button of buttons) button.click();
    expect(vi.mocked(options.copyText).mock.calls).toEqual([["cargo test"], ["cargo clippy -- -D warnings"]]);
  });

  it("keeps a draft apart from two alert presses until each receipt is settled", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    const first = open({ replyKey });
    const input = first.container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    input.value = "My draft";
    input.dispatchEvent(new Event("input"));
    for (const text of ["Next", "Then"]) {
      putBack(localStorage, "computer", agentBox("agent"), { text, clientId: text, interactionSessionId: "old" });
      controller?.restoreReply();
    }
    expect(input.value).toBe("Next");
    controller?.dispose();
    const { container, options } = open({ replyKey });
    const box = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    for (const text of ["Next", "Then"]) {
      expect(box.value).toBe(text);
      container.querySelector<HTMLButtonElement>(".chat__send")!.click();
      await flush();
      expect(options.act).toHaveBeenLastCalledWith({ kind: "send", text, actionId: text, expectedInteractionSessionId: "old" });
    }
    expect(box.value).toBe("My draft");
    expect(keptDraft(localStorage, "computer", agentBox("agent"))?.text).toBe("My draft");
  });

  it("persists a restored draft's press before the Chat can close without a receipt", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "done" })
      .mockImplementationOnce(() => new Promise(() => {}))
      .mockResolvedValueOnce({ state: "done" });
    const actionId = vi.fn().mockReturnValueOnce("sent").mockReturnValue("different");
    const first = open({ replyKey, act, actionId });
    const input = first.container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    input.value = "Draft";
    input.dispatchEvent(new Event("input"));
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "old", interactionSessionId: "first" });
    controller?.restoreReply();
    const send = first.container.querySelector<HTMLButtonElement>(".chat__send")!;
    send.click();
    await flush();
    expect(input.value).toBe("Draft");
    send.click();
    controller?.dispose();
    const again = open({ replyKey, act, actionId });
    expect(again.container.querySelector<HTMLTextAreaElement>(".chat__input")!.value).toBe("Draft");
    again.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    const draft = { kind: "send", text: "Draft", actionId: "sent" };
    expect(act.mock.calls.slice(1)).toEqual([[draft], [draft]]);
  });

  it.each(["restored draft", "edited reply", "unedited retry"])(
    "keeps a reopened %s uncertain when a retry is refused before lookup", async (kind) => {
      localStorage.clear();
      const replyKey = { hubId: "computer", agentId: "agent" };
      const box = agentBox("agent");
      if (kind === "restored draft") keepDraft(localStorage, "computer", box, { text: "Draft" }, () => true);
      else putBack(localStorage, "computer", box, { text: "Next", clientId: "old", interactionSessionId: "first" });
      const act = vi.fn<AgentChatViewOptions["act"]>()
        .mockImplementationOnce(() => new Promise(() => {}))
        .mockResolvedValueOnce({ state: "refused", code: "runtime_unavailable" })
        .mockResolvedValueOnce({ state: "done" });
      const actionId = vi.fn().mockReturnValueOnce("new").mockReturnValue("different");
      const first = open({ replyKey, act, actionId });
      if (kind === "edited reply") send(first.container, "Edited");
      else first.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
      controller?.dispose();

      const { container } = open({ replyKey, act, actionId });
      const input = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
      const note = container.querySelector<HTMLElement>(".chat__note")!;
      const button = container.querySelector<HTMLButtonElement>(".chat__send")!;
      const text = kind === "restored draft" ? "Draft" : kind === "edited reply" ? "Edited" : "Next";
      const press = kind === "unedited retry"
        ? { kind: "send", text, actionId: "old", expectedInteractionSessionId: "first" }
        : { kind: "send", text, actionId: "new" };
      expect(act.mock.calls).toEqual([[press]]);
      expect(input.value).toBe(text);
      expect(note.hidden).toBe(false);
      expect(note.textContent).toBe(t("agentChat.uncertain"));

      button.click();
      await flush();
      expect(input.value).toBe(text);
      expect(note.hidden).toBe(false);
      expect(note.textContent).toBe(t("agentChat.uncertain"));
      expect(keptDraft(localStorage, "computer", box)?.replies?.[0]).toMatchObject({
        text, clientId: press.actionId, uncertain: true,
      });

      button.click();
      await flush();
      expect(act.mock.calls).toEqual([[press], [press], [press]]);
      expect(input.value).toBe("");
      expect(note.hidden).toBe(true);
      expect(keptDraft(localStorage, "computer", box)).toBeUndefined();
    },
  );

  it("keeps a send with an unrecognized receipt uncertain across reopening", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "saved", interactionSessionId: "first" });
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "unrecognized" })
      .mockResolvedValueOnce({ state: "refused", code: "conversation_changed" });
    const first = open({ replyKey, act });
    first.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    expect(first.container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.uncertain"));
    controller?.dispose();
    const { container } = open({ replyKey, act });
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Next");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.uncertain"));
    container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    const press = { kind: "send", text: "Next", actionId: "saved", expectedInteractionSessionId: "first" };
    expect(act.mock.calls).toEqual([[press], [press]]);
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.identityChanged"));
    expect(keptDraft(localStorage, "computer", agentBox("agent"))?.replies).toEqual([{ text: "Next", conversationChanged: true }]);
  });

  it.each([
    [{ code: "agent_not_found" }, t("agentChat.refused.agentNotFound")],
    [{ code: "rejected", reason: "phone_not_allowed" }, t("answer.phoneNotAllowed")],
    [{ code: "rejected", detail: "Busy" }, t("agentChat.refused.rejected", { detail: "Busy" })],
    [{ code: "runtime_unavailable" }, t("agentChat.refused.runtimeUnavailable")],
  ] as const)("keeps the specific refusal for a returned reply (%j)", async (refusal, expected) => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "saved" });
    const act = vi.fn<AgentChatViewOptions["act"]>().mockResolvedValue({ state: "refused", ...refusal });
    const { container } = open({ replyKey, act });
    container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Next");
    expect(container.querySelector(".chat__note")?.textContent).toBe(expected);
    expect(keptDraft(localStorage, "computer", agentBox("agent"))?.replies?.[0]?.uncertain).toBeFalsy();
  });

  it("gives a new press after editing an uncertain reply its own refusal", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "saved", uncertain: true });
    const act = vi.fn<AgentChatViewOptions["act"]>().mockResolvedValue({ state: "refused", code: "agent_not_found" });
    const { container } = open({ replyKey, act });
    send(container, "Edited");
    await flush();
    expect(act).toHaveBeenCalledWith({ kind: "send", text: "Edited", actionId: "press-1" });
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.refused.agentNotFound"));
    expect(keptDraft(localStorage, "computer", agentBox("agent"))?.replies).toEqual([{ text: "Edited", clientId: "press-1" }]);
  });

  it.each(["", "Earlier draft"])("clears each returned note before restoring the next reply or draft %s", async (draft) => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    const box = agentBox("agent");
    if (draft) keepDraft(localStorage, "computer", box, { text: draft }, () => true);
    putBack(localStorage, "computer", box, { text: "First", clientId: "one", uncertain: true });
    putBack(localStorage, "computer", box, { text: "Second", clientId: "two" });
    const { container } = open({ replyKey });
    const input = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    const note = container.querySelector<HTMLElement>(".chat__note")!;
    const clear = () => {
      input.value = "";
      input.dispatchEvent(new Event("input"));
    };
    expect(input.value).toBe("First");
    expect(note.textContent).toBe(t("agentChat.uncertain"));
    clear();
    expect(input.value).toBe("Second");
    expect(note.textContent).toBe(t("chat.returned.notSent"));
    clear();
    expect(input.value).toBe(draft);
    expect(note.hidden).toBe(true);
    expect(note.textContent).toBe("");
  });

  it("keeps the original words after undoing a saved edit and retrying without a receipt", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), {
      text: "Original", edited: "Old edit", clientId: "saved", interactionSessionId: "first",
    });
    const act = vi.fn<AgentChatViewOptions["act"]>().mockResolvedValue({ state: "unknown" });
    const { container } = open({ replyKey, act });
    const input = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    expect(input.value).toBe("Old edit");
    send(container, "Original");
    await flush();
    expect(act).toHaveBeenCalledWith({ kind: "send", actionId: "saved", text: "Original", expectedInteractionSessionId: "first" });
    expect(input.value).toBe("Original");
    controller?.dispose();
    const reopened = open({ replyKey });
    expect(reopened.container.querySelector<HTMLTextAreaElement>(".chat__input")!.value).toBe("Original");
    expect(reopened.container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.uncertain"));
  });

  it.each(["saved", undefined])("renews a rejected press (%s) while checking the same conversation", async (clientId) => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId, interactionSessionId: "first" });
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "refused", code: "rejected" }).mockResolvedValueOnce({ state: "done" });
    const actionId = vi.fn().mockReturnValueOnce("new-1").mockReturnValue("new-2");
    const first = open({ replyKey, act, actionId });
    first.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    controller?.dispose();
    const again = open({ replyKey, act, actionId });
    again.container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    const checked = { kind: "send", text: "Next", expectedInteractionSessionId: "first" };
    expect(act.mock.calls).toEqual([
      [{ ...checked, actionId: clientId ?? "new-1" }],
      [{ ...checked, actionId: clientId ? "new-1" : "new-2" }],
    ]);
  });

  it.each(["alert", "Send"])("explains a reply that was not sent and restores its text after %s", async (from) => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), {
      text: "Next", clientId: "saved", interactionSessionId: "first", uncertain: from === "Send",
    });
    const act = vi.fn<AgentChatViewOptions["act"]>().mockResolvedValue({ state: "refused", code: "rejected" });
    const { container } = open({ replyKey, act });
    await flush();
    const note = container.querySelector<HTMLElement>(".chat__note")!;
    if (from === "Send") {
      expect(note.textContent).toBe(t("agentChat.uncertain"));
      container.querySelector<HTMLButtonElement>(".chat__send")!.click();
      await flush();
      expect(act).toHaveBeenCalledTimes(1);
    } else expect(act).not.toHaveBeenCalled();
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Next");
    expect(note.hidden).toBe(false);
    expect(note.textContent).toBe(t("chat.returned.notSent"));
  });

  it("explains a replacement confirmed in the background before sending into the current Chat", async () => {
    localStorage.clear();
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", conversationChanged: true });
    const { container, options } = open({ replyKey: { hubId: "computer", agentId: "agent" } });
    await flush();
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Next");
    expect(container.querySelector<HTMLElement>(".chat__note")?.hidden).toBe(false);
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.identityChanged"));
    expect(options.act).not.toHaveBeenCalled();
    container.querySelector<HTMLButtonElement>(".chat__send")!.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith({ kind: "send", text: "Next", actionId: "press-1" });
  });

  it("retries edited returned words after a lost receipt without losing the edit", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "old", interactionSessionId: "first" });
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "unknown" }).mockResolvedValueOnce({ state: "done" });
    const actionId = vi.fn().mockReturnValueOnce("new-1").mockReturnValue("new-2");
    const { container } = open({ replyKey, act, actionId });
    const input = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    input.value = "A change";
    input.dispatchEvent(new Event("input"));
    const button = container.querySelector<HTMLButtonElement>(".chat__send")!;
    button.click();
    await flush();
    expect(input.value).toBe("A change");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.uncertain"));
    button.click();
    await flush();
    expect(act.mock.calls).toEqual([
      [{ kind: "send", actionId: "new-1", text: "A change" }],
      [{ kind: "send", actionId: "new-1", text: "A change" }],
    ]);
  });

  it("releases the old conversation only after its replacement is confirmed", async () => {
    localStorage.clear();
    const replyKey = { hubId: "computer", agentId: "agent" };
    putBack(localStorage, "computer", agentBox("agent"), { text: "Next", clientId: "saved", interactionSessionId: "old" });
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "refused", code: "agent_not_found" })
      .mockResolvedValueOnce({ state: "refused", code: "conversation_changed" })
      .mockResolvedValueOnce({ state: "done" });
    const { container } = open({ replyKey, act });
    const submit = async () => {
      container.querySelector<HTMLButtonElement>(".chat__send")!.click();
      await flush();
    };
    await submit();
    await submit();
    expect(act).toHaveBeenCalledTimes(2);
    for (const [action] of act.mock.calls) {
      expect(action).toMatchObject({ text: "Next", actionId: "saved", expectedInteractionSessionId: "old" });
    }
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Next");
    expect(container.querySelector<HTMLElement>(".chat__note")?.hidden).toBe(false);
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("chat.returned.identityChanged"));
    await submit();
    expect(act).toHaveBeenLastCalledWith({ kind: "send", text: "Next", actionId: "press-1" });
    expect(keptDraft(localStorage, "computer", agentBox("agent"))).toBeUndefined();
  });

  it("sends a message and reads the timeline again", async () => {
    const { container, options } = open();
    await flush();
    send(container, "Run the tests");
    await flush();
    expect(options.act).toHaveBeenCalledWith({ kind: "send", actionId: "press-1", text: "Run the tests" });
    expect(options.fetch).toHaveBeenCalledTimes(2);
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("");
  });

  it("gives a refused message back to the composer and says why", async () => {
    const { container } = open({
      act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "refused", code: "runtime_unavailable" })),
    });
    await flush();
    send(container, "Run the tests");
    await flush();
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.value).toBe("Run the tests");
    expect(container.querySelector(".chat__note")?.textContent).toBe(t("agentChat.refused.runtimeUnavailable"));
  });

  it("interrupts the running turn it shows", async () => {
    const { container, options } = open({
      fetch: vi.fn(async () => answer(timeline({ turn: { turn_id: "turn-7" }, live_text: "Looking" }))),
    });
    await flush();
    const stop = container.querySelector<HTMLButtonElement>(".agent-chat__stop");
    expect(stop?.hidden).toBe(false);
    expect(container.querySelector(".agent-chat__live")?.textContent).toContain("Looking");
    // In the field beside Send, and a press on it keeps the keyboard up.
    const field = [...(container.querySelector(".chat__field")?.children ?? [])];
    expect(field.map((node) => node.className)).toEqual(["chat__input", "agent-chat__stop", "chat__send"]);
    const press = new Event("pointerdown", { bubbles: true, cancelable: true });
    stop?.dispatchEvent(press);
    expect(press.defaultPrevented).toBe(true);
    stop?.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith({ kind: "interrupt", actionId: "press-1", turnId: "turn-7" });
  });

  it.each([
    ["the computer says the agent cannot stop", { cannot_stop: true }, true],
    ["the computer says nothing, as an older one does", {}, false],
  ])("shows Stop during a turn unless %s", async (_, said, hidden) => {
    const { container } = open({
      fetch: vi.fn(async () => answer(timeline({ turn: { turn_id: "turn-7", ...said }, live_text: "Looking" }))),
    });
    await flush();
    expect(container.querySelector<HTMLButtonElement>(".agent-chat__stop")?.hidden).toBe(hidden);
    expect(container.querySelector(".agent-chat__live")?.textContent).toContain("Looking");
    expect(container.querySelector<HTMLTextAreaElement>(".chat__input")?.disabled).toBe(false);
  });

  it("denies a permission request it knows by name only, and says where it is allowed", async () => {
    vi.useFakeTimers();
    const { container, options } = open({
      fetch: vi.fn(async () =>
        answer(timeline({ pending: [{ request_id: "request-1", kind: "permission", tool_name: "Bash", display_name: null }] })),
      ),
      act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
    });
    await flush();
    const card = container.querySelector<HTMLElement>(".agent-chat__card");
    expect(card?.dataset.request).toBe("request-1");
    expect(card?.textContent).toContain(t("agentChat.permission.named", { tool: "Bash" }));
    expect(card?.textContent).toContain(t("agentChat.permission.hint"));
    const buttons = [...(card?.querySelectorAll("button") ?? [])];
    expect(buttons.map((button) => button.textContent)).toEqual([t("agentChat.permission.deny")]);
    const [deny] = buttons;
    deny?.click();
    expect(options.act).not.toHaveBeenCalled();
    await stood(deny);
    deny?.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith({
      kind: "answer",
      actionId: "press-1",
      requestId: "request-1",
      answer: { kind: "permission", allow: false },
    });
  });

  describe("a connector to reconnect", () => {
    beforeEach(() => vi.useFakeTimers());

    const url = "https://chatgpt.com/apps/github/connector_1";
    const why = "Reconnect GitHub on ChatGPT to restore access for this request.";
    const reconnect = (changes: object = {}) =>
      ({ request_id: "request-1", kind: "reconnect", connector: "GitHub", message: why, url, ...changes }) as const;
    const shown = async (pending: ReturnType<typeof reconnect>) => {
      const openLink = vi.fn();
      const { container, options } = open({
        fetch: vi.fn(async () => answer(timeline({ pending: [pending] }))),
        act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
        openLink,
      });
      await flush();
      const card = container.querySelector<HTMLElement>(".agent-chat__card");
      const button = (key: string) =>
        [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].find(
          (found) => found.textContent === t(`agentChat.reconnect.${key}`),
        );
      const ready = (key: string) => stood(button(key));
      return { card, button, ready, openLink, act: options.act };
    };

    it("names it, why it is needed and where its page is", async () => {
      const { card, openLink } = await shown(reconnect());
      expect(card?.textContent).toContain(t("agentChat.reconnect.title", { connector: "GitHub" }));
      expect(card?.textContent).toContain(why);
      expect(card?.textContent).toContain(t("agentChat.reconnect.opens", { host: "chatgpt.com" }));
      expect(openLink).not.toHaveBeenCalled();
    });

    it("opens its page only when pressed, and answers only once the person says so", async () => {
      const { button, ready, openLink, act } = await shown(reconnect());
      button("open")?.click();
      expect(openLink).not.toHaveBeenCalled();
      await ready("open");
      button("open")?.click();
      expect(openLink).toHaveBeenCalledExactlyOnceWith(url);
      await flush();
      expect(act).not.toHaveBeenCalled();

      button("done")?.click();
      await flush();
      expect(act).toHaveBeenCalledExactlyOnceWith({
        kind: "answer",
        actionId: "press-1",
        requestId: "request-1",
        answer: { kind: "reconnect", reconnected: true },
      });
    });

    it("takes a press on any button once one of them looks ready, however long the card took to draw (#4341)", async () => {
      // Every read of the clock is a little later than the one before it.
      const clock = vi.spyOn(performance, "now");
      let reads = 0;
      clock.mockImplementation(() => Date.now() + 0.4 * ++reads);
      try {
        const { button, openLink } = await shown(reconnect());
        for (let passed = 0; button("decline")?.disabled && passed < 2 * NEW_CARD_HOLD_MS; passed++) {
          await vi.advanceTimersByTimeAsync(1);
        }
        expect(button("decline")?.disabled).toBe(false);
        button("open")?.click();
        expect(openLink).toHaveBeenCalledExactlyOnceWith(url);
      } finally {
        clock.mockRestore();
      }
    });

    it("can be declined", async () => {
      const { button, ready, openLink, act } = await shown(reconnect());
      await ready("decline");
      button("decline")?.click();
      await flush();
      expect(act).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({ answer: { kind: "reconnect", reconnected: false } }),
      );
      expect(openLink).not.toHaveBeenCalled();
    });

    it("offers no page it would not open, only a way to decline", async () => {
      for (const unsafe of ["http://chatgpt.com/apps", "https://chatgpt.com@example.test/", "javascript:alert(1)"]) {
        const { card, button, ready } = await shown(reconnect({ url: unsafe }));
        await ready("decline");
        expect([...(card?.querySelectorAll("button") ?? [])]).toEqual([button("decline")]);
        expect(card?.textContent).toContain(t("agentChat.pending.elsewhere"));
      }
    });
  });

  it("offers Allow only for a request its computer sent whole, under the name of how long it holds", async () => {
    const deny = t("agentChat.permission.deny");
    const once = t("agentChat.permission.allow");
    const hidden = String.fromCodePoint(0x200b);
    for (const [request, buttons] of [
      [{ summary: "npm test\nnpm run lint", whole: true }, [deny, once]],
      [{ summary: "npm test", whole: true, allow_scope: "turn" }, [deny, t("agentChat.permission.allowForTurn")]],
      [{ summary: "npm test", whole: true, allow_scope: "week" }, [deny]],
      [{ summary: "npm test", whole: false }, [deny]],
      [{ summary: "npm test" }, [deny]],
      [{ whole: true }, [deny]],
      // What the phone has to take out, or cannot read, is not whole here.
      [{ summary: `npm${hidden} test`, whole: true }, [deny]],
      [{ summary: "x".repeat(3000), whole: true }, [deny]],
    ] as const) {
      const pending = [{ request_id: "r", kind: "permission", tool_name: "Bash", display_name: "Run", ...request } as const];
      const { container } = open({ fetch: vi.fn(async () => answer(timeline({ pending }))) });
      await flush();
      const card = container.querySelector(".agent-chat__card");
      const shown = [...(card?.querySelectorAll("button") ?? [])].map((button) => button.textContent);
      expect(shown, JSON.stringify(request).slice(0, 80)).toEqual(buttons);
      expect(card?.textContent).toContain(t("agentChat.permission.named", { tool: "Bash" }));
      expect(card?.textContent?.includes(t("agentChat.permission.hint"))).toBe(buttons.length === 1);
      if (buttons.length > 1) expect(card?.querySelector("pre")?.textContent).toBe(request.summary);
      controller?.dispose();
      document.body.replaceChildren();
    }
  });

  describe("a request that changes files", () => {
    const outside = { path: "/Users/you/notes/today.md", change: "add", outside_workspace: true };
    const inside = { path: "/work/app/src/login.ts", change: "update" };
    const deny = t("agentChat.permission.deny");
    const once = t("agentChat.permission.allow");

    async function cardOf(request: object) {
      const pending = [{ request_id: "r", kind: "permission", summary: "[]", ...request } as const];
      const { container, options } = open({
        fetch: vi.fn(async () => answer(timeline({ pending }))),
        act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
      });
      await flush();
      const card = container.querySelector<HTMLElement>(".agent-chat__card");
      if (!card) throw new Error("no card");
      const buttons = [...card.querySelectorAll("button")];
      return { card, options, buttons, labels: buttons.map((button) => button.textContent) };
    }

    afterEach(() => {
      controller?.dispose();
      document.body.replaceChildren();
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    });

    it.each([["en", "Show all 13 lines"], ["ko", "13줄 모두 보기"]] as const)(
      "keeps all signed lines under their own paths and folds after twelve in %s",
      async (language, label) => {
        saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
        const { card, labels } = await cardOf({
          whole_with_files: true, summary: "Reason",
          files: [
            { ...outside, diff: "+one\n".repeat(12) + "+last\n" },
            { ...inside, diff: "--- a\n+++ b\n@@ -1 +1 @@\n-gone\n+새\n\\ No newline at end of file\n" },
          ],
        });
        const [first, second] = card.querySelectorAll(".agent-chat__file");
        expect(first?.querySelectorAll(".diff__row")).toHaveLength(12);
        expect(second?.querySelectorAll(".diff__row")).toHaveLength(6);
        expect(second?.querySelector(".diff__row--removed .diff__body")?.textContent).toBe("gone");
        expect(second?.querySelector(".diff__row--added .diff__sign")?.textContent).toBe("+");
        expect(second?.textContent).toContain("\\ No newline at end of file");
        expect(card.querySelector("pre")?.textContent).toBe("Reason");
        expect(labels).not.toContain(t("agentChat.permission.allow"));
        expect(labels).toContain(language === "ko" ? "변경 모두 보기" : "Show all changes");
        const show = first?.querySelector("button");
        expect(show?.textContent).toBe(label);
        show?.click();
        expect(first?.querySelectorAll(".diff__row")).toHaveLength(13);
        expect(first?.textContent).toContain("last");
        expect(card.querySelector(".pair-button--solid")?.textContent).toBe(t("agentChat.permission.allow"));
      },
    );

    const change = { ...inside, diff: "+one\n".repeat(14) };
    const action = (card: HTMLElement, label: string) =>
      [...card.querySelectorAll("button")].find((button) => button.textContent === label);

    it("opens all changes in this card, focuses the first new row and holds Allow against a second tap", async () => {
      vi.useFakeTimers();
      const { card, options } = await cardOf({
        whole_with_files: true, files: [change, { ...outside, diff: "+two\n".repeat(15) }],
      });
      const column = card.parentElement!;
      column.scrollTop = 52;
      expect(action(card, once)).toBeUndefined();
      const show = action(card, "Show all changes")!;
      await stood(show);
      expect(show.classList.contains("pair-button--outline")).toBe(true);
      show.focus();
      show.click();
      expect(document.activeElement).toBe(card.querySelectorAll(".diff__row")[12]);
      expect(card.querySelectorAll(".diff__row")).toHaveLength(29);
      expect(column.scrollTop).toBe(52);
      expect(action(card, "Show all changes")).toBeUndefined();
      const allow = action(card, once)!;
      expect(allow.disabled).toBe(true);
      expect(action(card, deny)?.disabled).toBe(false);
      // A disabled button still gets pointerdown, which would blur the revealed line.
      const second = new Event("pointerdown", { bubbles: true, cancelable: true });
      allow.dispatchEvent(second);
      expect(second.defaultPrevented).toBe(true);
      allow.click();
      expect(options.act).not.toHaveBeenCalled();
      await stood(allow);
      allow.click();
      await flush();
      expect(options.act).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        answer: { kind: "permission", allow: true, shown: { scope: "once", files: true, diffs: true } },
      }));
    });

    it("denies a still folded change without any proof", async () => {
      vi.useFakeTimers();
      const { card, options } = await cardOf({ whole_with_files: true, files: [change] });
      expect(action(card, once)).toBeUndefined();
      const no = action(card, deny)!;
      await stood(no);
      no.click();
      await flush();
      expect(options.act).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        answer: { kind: "permission", allow: false },
      }));
    });

    it("requires both long files even when opened individually", async () => {
      vi.useFakeTimers();
      const { card } = await cardOf({
        whole_with_files: true, files: [change, { ...outside, diff: change.diff }],
      });
      const [first, second] = card.querySelectorAll<HTMLButtonElement>(".agent-chat__show-diff");
      await stood(first);
      first.click();
      expect(action(card, once)).toBeUndefined();
      expect(action(card, "Show all changes")).toBeDefined();
      second.click();
      expect(action(card, "Show all changes")).toBeUndefined();
      expect(action(card, once)?.disabled).toBe(true);
      await stood(action(card, once));
    });

    it("names the file in the fold and moves focus to the first revealed row", async () => {
      const { card } = await cardOf({ files: [{ ...inside, diff: "+one\n".repeat(14) }] });
      const show = card.querySelector<HTMLButtonElement>(".agent-chat__show-diff")!;
      expect(show.getAttribute("aria-label")).toContain(inside.path);
      expect(show.getAttribute("aria-label")).toContain(show.textContent);
      show.focus();
      show.click();
      expect(document.activeElement).toBe(card.querySelectorAll(".diff__row")[12]);
    });

    it("marks each tab without changing the text a person copies", async () => {
      const { card, labels } = await cardOf({
        whole_with_files: true, summary: null,
        files: [{ ...inside, diff: "@@ -1 +1 @@\n-old\n+\tbuild\tall\n" }],
      });
      const body = card.querySelector(".diff__row--added .diff__body")!;
      expect(body.querySelectorAll(".agent-chat__tab")).toHaveLength(2);
      expect(body.textContent).toBe("\tbuild\tall");
      expect(labels).toEqual([deny, once]);
    });

    it.each([
      ["en", "This change isn't shown here.", "Empty file"],
      ["ko", "이 변경은 여기에 표시되지 않습니다.", "빈 파일"],
    ] as const)("distinguishes omitted changes and empty files in %s", async (language, omitted, empty) => {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
      const { card, labels } = await cardOf({
        summary: null, files: [{ ...outside, diff: "+one\n" }, inside],
      });
      expect(card.querySelectorAll(".agent-chat__file")[1].textContent).toContain(omitted);
      expect(labels).toEqual([t("agentChat.permission.deny")]);
      controller?.dispose();
      const complete = await cardOf({
        whole_with_files: true, summary: null,
        files: [{ ...outside, diff: "" }, { ...inside, change: "delete", diff: "" }],
      });
      expect(complete.card.querySelectorAll(".agent-chat__file")).toHaveLength(2);
      for (const file of complete.card.querySelectorAll(".agent-chat__file")) {
        expect(file.textContent).toContain(empty);
      }
      expect(complete.labels).toContain(t("agentChat.permission.allow"));
    });

    it("keeps only the opened path through Chat redraws until its request leaves", async () => {
      vi.useFakeTimers();
      const { watch, notify } = watchable();
      const edit = {
        request_id: "edit", kind: "permission" as const, whole_with_files: true,
        files: [inside, outside].map((file) => ({ ...file, diff: "+line\n".repeat(13) })),
      };
      let page = timeline({ pending: [edit] });
      const { container, options } = open({ watch, fetch: async () => answer(page) });
      await flush();
      const redraw = async (pending: AgentChatTimeline["pending"]) => {
        page = timeline({ pending });
        notify[0]("changed");
        await vi.advanceTimersByTimeAsync(1000);
      };
      const sizes = () => [...container.querySelectorAll(".agent-chat__diff")].map((d) => d.querySelectorAll(".diff__row").length);
      container.querySelector<HTMLButtonElement>(".agent-chat__show-diff")!.click();
      await redraw([edit, { ...edit, request_id: "next" }]);
      expect(sizes()).toEqual([13, 12, 12, 12]);
      const [first, next] = container.querySelectorAll<HTMLElement>(".agent-chat__card");
      action(first, "Show all changes")!.click();
      expect(sizes()).toEqual([13, 13, 12, 12]);
      expect(action(next, once)).toBeUndefined();
      const stale = action(first, once)!;
      await redraw([{ ...edit, files: [edit.files[0], { ...edit.files[1], diff: "+other\n".repeat(13) }] }]);
      expect(sizes()).toEqual([12, 12]);
      expect(action(container, once)).toBeUndefined();
      stale.click();
      expect(options.act).not.toHaveBeenCalled();
      await redraw([]);
      await redraw([edit]);
      expect(sizes()).toEqual([12, 12]);
    });

    it("shows twelve lines without a fold and keeps the older computer's text when there is no diff", async () => {
      const { card, labels } = await cardOf({
        files: [{ ...inside, diff: "+line\n".repeat(12) }], whole_with_files: true, summary: null,
      });
      expect(card.querySelectorAll(".diff__row")).toHaveLength(12);
      expect(labels).toEqual([deny, once]);
      controller?.dispose();
      const legacy = await cardOf({ files: [inside], whole: true, summary: '{"changes":[]}' });
      expect(legacy.card.querySelector("pre")?.textContent).toBe('{"changes":[]}');
      expect(legacy.labels).toEqual([deny, once]);
    });

    it("keeps only Deny beside an incomplete change", async () => {
      const { labels, card } = await cardOf({ files: [{ ...inside, diff: "-gone\n" }, outside], summary: null });
      expect(card.querySelector(".diff__row--removed")).not.toBeNull();
      expect(labels).toEqual([deny]);
    });

    it("lists those outside the working folder first, each with what happens to it and where it really is", async () => {
      const { card } = await cardOf({
        files: [
          outside,
          { path: "link/a.txt", change: "update", target: "/etc/a.txt", moved_to: "/etc/b.txt", outside_workspace: true },
          inside,
        ],
        more_files: 2,
        whole_with_files: true,
      });
      expect(card.textContent).toContain(t("agentChat.permission.files"));
      const spoken = [...card.querySelectorAll(".agent-chat__file-spoken")].map((path) => {
        const text = path.textContent;
        expect(path.nextElementSibling?.textContent).toBe(text);
        path.remove();
        return text;
      });
      expect(spoken).toEqual([outside.path, "link/a.txt", "/etc/a.txt", "/etc/b.txt", inside.path]);
      const groups = [...card.querySelectorAll(".agent-chat__file-group")].map((group) => ({
        heading: group.querySelector("p")?.textContent,
        rows: [...group.querySelectorAll("li")].map((row) => [...row.children].map((part) => part.textContent)),
        last: group.querySelector("li:last-child")?.textContent,
      }));
      expect(groups[0]).toMatchObject({
        heading: t("agentChat.files.outside"),
        rows: [
          [t("agentChat.files.add"), outside.path],
          [
            t("agentChat.files.move"),
            `link/a.txt${t("agentChat.files.actualLocation")} /etc/a.txt${t("agentChat.files.newLocation")} /etc/b.txt`,
          ],
        ],
      });
      expect(groups[1]).toMatchObject({
        heading: t("agentChat.files.inside"),
        rows: [[t("agentChat.files.update"), inside.path], []],
        last: t("agentChat.files.more", { count: 2 }),
      });
    });

    it("offers Allow once its card shows every file outside, and says that it showed them", async () => {
      vi.useFakeTimers();
      const { buttons, labels, options } = await cardOf({ files: [outside, inside], whole_with_files: true });
      expect(labels).toEqual([deny, once]);
      await stood(buttons[1]);
      buttons[1]?.click();
      await flush();
      expect(options.act).toHaveBeenCalledWith(
        expect.objectContaining({ answer: { kind: "permission", allow: true, shown: { scope: "once", files: true } } }),
      );
    });

    it("says nothing of files with the Allow of a request that is whole without them", async () => {
      vi.useFakeTimers();
      const { buttons, labels, options } = await cardOf({ files: [inside], whole: true });
      expect(labels).toEqual([deny, once]);
      await stood(buttons[1]);
      buttons[1]?.click();
      await flush();
      expect(options.act).toHaveBeenCalledWith(
        expect.objectContaining({ answer: { kind: "permission", allow: true, shown: { scope: "once" } } }),
      );
    });

    it.each([
      ["its computer does not say it is whole with them", { files: [outside] }],
      ["it lists no file outside", { files: [inside], whole_with_files: true }],
      ["it lists no file at all", { whole_with_files: true }],
      ["it does to one what this phone cannot name", { files: [{ ...outside, change: "unknown" }], whole_with_files: true }],
      ["Allow would hold longer", { files: [outside], whole_with_files: true, allow_scope: "turn" }],
      ["the card cannot show its text", { files: [outside], whole_with_files: true, summary: "x".repeat(3000) }],
    ])("offers only Deny when %s", async (_why, request) => {
      const { card, labels } = await cardOf(request);
      expect(labels).toEqual([deny]);
      expect(card.textContent).toContain(t("agentChat.permission.hint"));
    });

    it("says how many files it does not list, without saying where they are", async () => {
      const { card } = await cardOf({ files: [outside, inside], more_files: 3 });
      expect(card.querySelector(".agent-chat__file-more")).toBeNull();
      expect(card.textContent).toContain(t("agentChat.files.notListed", { count: 3 }));
    });
  });

  it("allows the request it shows, under the scope its card names", async () => {
    vi.useFakeTimers();
    try {
      const request = (id: string, allow_scope?: string) =>
        ({ request_id: id, kind: "permission", tool_name: "Bash", display_name: null, summary: id, whole: true, allow_scope }) as const;
      let pending = [request("request-1"), request("request-2", "turn")];
      const { container, options } = open({
        fetch: vi.fn(async () => answer(timeline({ pending }))),
        act: vi.fn(async (): Promise<AgentChatActionAnswer> => {
          pending = pending.slice(1);
          return { state: "done" };
        }),
      });
      const press = async (label: string) => {
        await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
        const button = [...container.querySelectorAll("button")].find((each) => each.textContent === label);
        button?.dispatchEvent(new Event("pointerdown"));
        button?.dispatchEvent(new MouseEvent("click", { detail: 1 }));
        await vi.advanceTimersByTimeAsync(100);
      };
      const cards = () => [...container.querySelectorAll<HTMLElement>(".agent-chat__card")];
      await vi.advanceTimersByTimeAsync(0);
      // The cards' place is kept by request (`requestCardsScroll.ts`).
      expect(cards().map((card) => card.dataset.request)).toEqual(["request-1", "request-2"]);
      await press(t("agentChat.permission.allow"));
      expect(options.act).toHaveBeenCalledWith({
        kind: "answer",
        actionId: "press-1",
        requestId: "request-1",
        answer: { kind: "permission", allow: true, shown: { scope: "once" } },
      });
      expect(cards().map((card) => card.dataset.request)).toEqual(["request-2"]);
      await press(t("agentChat.permission.allowForTurn"));
      expect(options.act).toHaveBeenLastCalledWith(
        expect.objectContaining({ requestId: "request-2", answer: { kind: "permission", allow: true, shown: { scope: "turn" } } }),
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("takes no press meant for the request that stood above", async () => {
    vi.useFakeTimers();
    try {
      const request = (id: string) =>
        ({ request_id: id, kind: "permission", tool_name: "Bash", display_name: null }) as const;
      let pending = [request("request-1"), request("request-2")];
      const { container, options } = open({
        fetch: vi.fn(async () => answer(timeline({ pending }))),
        act: vi.fn(async (): Promise<AgentChatActionAnswer> => {
          pending = [request("request-2")];
          return { state: "done" };
        }),
      });
      await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
      const press = () => {
        const deny = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].find(
          (button) => button.textContent === t("agentChat.permission.deny"),
        );
        deny?.dispatchEvent(new Event("pointerdown"));
        deny?.dispatchEvent(new MouseEvent("click", { detail: 1 }));
      };
      press();
      await vi.advanceTimersByTimeAsync(100);
      expect(container.querySelectorAll(".agent-chat__card")).toHaveLength(1);
      press();
      await vi.advanceTimersByTimeAsync(100);
      expect(options.act).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);
      press();
      expect(options.act).toHaveBeenLastCalledWith(expect.objectContaining({ requestId: "request-2" }));
    } finally {
      vi.useRealTimers();
    }
  });

  it("answers a question once every question has an answer", async () => {
    vi.useFakeTimers();
    const { container, options } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            pending: [
              {
                request_id: "request-2",
                kind: "question",
                questions: [
                  {
                    id: "db",
                    question: "Which database?",
                    options: [{ label: "SQLite" }, { label: "Postgres" }],
                    multi_select: false,
                    allow_other: true,
                    is_secret: false,
                  },
                ],
              },
            ],
          }),
        ),
      ),
      act: vi.fn(async (): Promise<AgentChatActionAnswer> => ({ state: "done" })),
    });
    await flush();
    expect(container.querySelector(".agent-chat__card[data-request]")).not.toBeNull();
    const submit = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].find(
      (button) => button.textContent === t("agentChat.question.submit"),
    );
    expect(submit?.disabled).toBe(true);
    const option = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__option")].find(
      (button) => button.textContent === "Postgres",
    );
    const other = container.querySelector<HTMLInputElement>(".agent-chat__other")!;
    const type = (text: string) => {
      other.value = text;
      other.dispatchEvent(new Event("input"));
    };
    // The card is still new: it takes text, but no choice and no Submit.
    option?.click();
    expect(option?.getAttribute("aria-pressed")).toBe("false");
    type("Mongo");
    expect(submit?.disabled).toBe(true);
    await stood(submit);
    type("");
    expect(submit?.disabled).toBe(true);
    option?.click();
    expect(option?.getAttribute("aria-pressed")).toBe("true");
    submit?.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith({
      kind: "answer",
      actionId: "press-1",
      requestId: "request-2",
      answer: { kind: "question", answers: { db: "Postgres" } },
    });
  });

  it("sends the choices tapped after writing a custom answer on the phone", async () => {
    vi.useFakeTimers();
    const question = {
      id: "checks", question: "Which checks?", options: [{ label: "Lint" }, { label: "Build" }],
      multi_select: true, allow_other: true, is_secret: false,
    };
    const pending = [{ request_id: "request-2", kind: "question" as const, questions: [question] }];
    const { container, options } = open({ fetch: async () => answer(timeline({ pending })) });
    await flush();
    const [lint, build] = container.querySelectorAll<HTMLButtonElement>(".agent-chat__option");
    const other = container.querySelector<HTMLInputElement>(".agent-chat__other")!;
    const submit = container.querySelector<HTMLButtonElement>(".agent-chat__card-actions button")!;
    await stood(lint);
    lint.click();
    other.value = "Only run tests";
    other.dispatchEvent(new Event("input"));
    expect.soft(lint.getAttribute("aria-pressed")).toBe("false");
    build.click();
    expect.soft(other.value).toBe("");
    submit.click();
    await flush();
    expect(options.act).toHaveBeenCalledWith(expect.objectContaining({
      requestId: "request-2", answer: { kind: "question", answers: { checks: "Build" } },
    }));
  });

  it("shows option descriptions whole on the chat's question card without hover (#3560)", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            pending: [
              {
                request_id: "request-desc",
                kind: "question",
                questions: [
                  {
                    id: "db",
                    question: "Which database?",
                    options: [
                      { label: "SQLite", description: "Fast local file store with zero external dependencies." },
                      { label: "Postgres", description: "Shared network database for multi-node deployments." },
                    ],
                    multi_select: false,
                    allow_other: false,
                    is_secret: false,
                  },
                ],
              },
            ],
          }),
        ),
      ),
    });
    await flush();

    const list = container.querySelector(".agent-chat__options");
    expect(list?.classList.contains("agent-chat__options--described")).toBe(true);
    const buttons = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__option")];
    expect(buttons).toHaveLength(2);
    expect(buttons.map((button) => button.title)).toEqual(["", ""]);
    expect(buttons.map((button) => button.querySelector(".agent-chat__option-label")?.textContent)).toEqual([
      "SQLite",
      "Postgres",
    ]);
    expect(buttons.map((button) => button.querySelector(".agent-chat__option-description")?.textContent)).toEqual([
      "Fast local file store with zero external dependencies.",
      "Shared network database for multi-node deployments.",
    ]);
  });

  it("drops Allow on the chat's permission card after answer_on_computer and keeps Deny and the reason (#3560)", async () => {
    vi.useFakeTimers();
    try {
      let pending: AgentChatTimeline["pending"] = [
        {
          request_id: "request-computer",
          kind: "permission",
          tool_name: "Bash",
          display_name: null,
          summary: "npm publish",
          whole: true,
        },
      ];
      const act = vi.fn(
        async (action: Parameters<AgentChatViewOptions["act"]>[0]): Promise<AgentChatActionAnswer> => {
          if (action.kind === "answer" && action.answer.kind === "permission" && action.answer.allow) {
            return { state: "refused", code: "rejected", reason: "answer_on_computer" };
          }
          pending = [];
          return { state: "done" };
        },
      );
      const { container } = open({
        fetch: vi.fn(async () => answer(timeline({ pending }))),
        act,
      });
      await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

      const cardButtons = () =>
        [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].map((b) => b.textContent);
      expect(cardButtons()).toEqual([t("agentChat.permission.deny"), t("agentChat.permission.allow")]);

      const allow = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].find(
        (button) => button.textContent === t("agentChat.permission.allow"),
      )!;
      allow.dispatchEvent(new Event("pointerdown"));
      allow.dispatchEvent(new MouseEvent("click", { detail: 1 }));
      await vi.advanceTimersByTimeAsync(100);

      expect(cardButtons()).toEqual([t("agentChat.permission.deny")]);
      const problem = container.querySelector(".agent-chat__card-problem");
      expect(problem?.getAttribute("role")).toBe("alert");
      expect(problem?.textContent).toBe(t("agentChat.refused.answerOnComputer"));
      // Reason stays on the card rather than duplicating in the composer note.
      expect(container.querySelector<HTMLElement>(".chat__note")?.hidden).toBe(true);

      // Deny still works on the same request.
      const deny = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__card button")].find(
        (button) => button.textContent === t("agentChat.permission.deny"),
      )!;
      deny.dispatchEvent(new Event("pointerdown"));
      deny.dispatchEvent(new MouseEvent("click", { detail: 1 }));
      await vi.advanceTimersByTimeAsync(100);
      expect(act).toHaveBeenCalledTimes(2);
      expect(container.querySelectorAll(".agent-chat__card")).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("draws quoted lines in an opened child-results notice without raw > (#2321)", async () => {
    const { container } = open({
      fetch: vi.fn(async () =>
        answer(
          timeline({
            items: [
              {
                sequence: 1,
                kind: "message",
                role: "user",
                text: "Final response:\n> `pnpm changelog` failed: no tag for 0.2.",
                notice: {
                  kind: "child_results",
                  parts: [{ name: "release-check", outcome: "error" }],
                },
              },
            ],
          }),
        ),
      ),
    });
    await flush();

    const quote = container.querySelector('[data-notice="child_results"] blockquote.chat__quote');
    expect(quote).not.toBeNull();
    expect(quote?.textContent).toBe("pnpm changelog failed: no tag for 0.2.");
    expect(quote?.querySelector("code.chat__inline-code")?.textContent).toBe("pnpm changelog");
    expect(quote?.textContent).not.toContain(">");
  });

  /** A turn that failed on an overloaded provider, as a computer since #2010 sends it. */
  const overloaded = (overrides: Partial<AgentChatTimeline> = {}) =>
    timeline({
      items: [
        { kind: "message", sequence: 1, role: "user", text: "Fix the build", client_message_id: "prompt-a" },
        { kind: "turn_failure_cause", sequence: 2, client_message_id: "prompt-a", error: "server_error", status: 529 },
        {
          kind: "error",
          sequence: 3,
          message: "API Error: 529 Overloaded.",
          code: "provider_assistant_error",
          client_message_id: "prompt-a",
        },
        { kind: "status", sequence: 4, state: "turn_failed", reason: "provider_error", client_message_id: "prompt-a" },
      ],
      latest_failure: { sequence: 4, user_input: "Fix the build" },
      ...overrides,
    });

  it.each(["en", "ko"] as const)("hides an unknown reason on the agent's screen in %s", async (language) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    try {
      const page = timeline({
        items: [{ kind: "status", sequence: 3, state: "turn_failed", reason: "future_internal_token" }],
        latest_failure: { sequence: 3 },
      });
      const { container } = open({ fetch: vi.fn(async () => answer(page)) });
      await flush();
      expect(container.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(language === "en" ? "Turn failed" : "응답 실패");
      expect(container.textContent).not.toContain("future_internal_token");
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it.each([
    [undefined, "agents.chat.lifecycle.turn_failed"],
    [presentTurnFailure("context_window_exceeded"), "agents.chat.turnFailure.contextWindowExceeded"],
  ] as const)("shows a current failure outside the loaded page without inventing a retry (%j)", async (listed, key) => {
    const page = timeline({
      items: [{ kind: "tool", sequence: 5, name: "Bash", state: "completed" }],
      latest_failure: { sequence: 4, user_input: "Fix the build" },
      history_complete: false, older: 5, latest: 5,
    });
    const { container } = open({ fetch: vi.fn(async () => answer(page)), turnFailure: () => listed });
    await flush();
    expect(container.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(t(key));
    expect(container.querySelector(".agent-chat__failure-actions")).toBeNull();
  });

  it("leads a failed turn with Dure's sentence, the provider's words beneath, and sends it again", async () => {
    const { container, options } = open({ fetch: vi.fn(async () => answer(overloaded())) });
    await flush();
    const failure = container.querySelector(".agent-chat__failure");
    expect(failure?.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(
      t("agents.chat.turnFailure.providerUnavailable"),
    );
    expect(failure?.querySelector(".agent-chat__failure-detail")?.textContent).toBe("API Error: 529 Overloaded.");
    // Said once: neither the bare status line nor the words as an error row.
    expect(container.querySelector(".agent-chat__status-row")).toBeNull();
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
    const retry = failure?.querySelector<HTMLButtonElement>(".agent-chat__failure-actions button");
    expect(retry?.textContent).toBe(t("chat.retry"));
    retry?.click();
    // While it is on its way, the failure offers nothing more.
    expect(container.querySelector(".agent-chat__failure-actions")).toBeNull();
    await flush();
    expect(options.act).toHaveBeenCalledWith({ kind: "send", actionId: "press-1", text: "Fix the build" });
    expect(options.fetch).toHaveBeenCalledTimes(2);
    // A read answered before the message arrived still names this failure:
    // it offers nothing, so the message is not sent twice.
    expect(container.querySelector(".agent-chat__failure-actions")).toBeNull();
    expect(options.act).toHaveBeenCalledTimes(1);
  });

  const LIMIT_WORDS = "You've hit your weekly limit · resets Dec 29 at 6pm";
  /** A turn the account's usage limit stopped, after another it had stopped. */
  const limited = (overrides: Partial<AgentChatTimeline> = {}) =>
    timeline({
      items: [
        { kind: "status", sequence: 1, state: "turn_failed", reason: "usage_limit", client_message_id: "prompt-a" },
        { kind: "message", sequence: 2, role: "user", text: "Go on", client_message_id: "prompt-b" },
        { kind: "turn_failure_cause", sequence: 3, client_message_id: "prompt-b", error: "rate_limit" },
        { kind: "error", sequence: 4, message: LIMIT_WORDS, code: "provider_assistant_error", client_message_id: "prompt-b" },
        { kind: "status", sequence: 5, state: "turn_failed", reason: "usage_limit", client_message_id: "prompt-b" },
      ],
      latest_failure: { sequence: 5, user_input: "Go on" },
      ...overrides,
    });

  it.each(["usage_limit", "rate_limit", "authentication_failed"])("offers Switch account only on a standing %s with a route", async (reason) => {
    let available = true;
    const change = vi.fn();
    const page = limited({
      items: [1, 5].map((sequence) => ({ kind: "status" as const, sequence, state: "turn_failed", reason })),
    });
    const { container, options } = open({
      fetch: vi.fn(async () => answer(page)),
      switchAccount: () => available ? change : undefined,
    });
    await flush();
    const buttons = () => [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__failure button")];
    expect(buttons().map((button) => button.textContent)).toEqual([t("account.action")]);
    expect(container.querySelector(".agent-chat__failure--quiet button")).toBeNull();
    buttons()[0].click();
    expect(change).toHaveBeenCalledOnce();
    expect(options.act).not.toHaveBeenCalled();
    available = false;
    controller?.listed();
    expect(buttons()).toHaveLength(0);
  });

  it("offers nothing for an off-page failure while the agent hands over", async () => {
    let report: ((notice: AgentLoadNotice) => void) | undefined;
    const { container } = open({
      load: { hubId: "hub", target: { agentId: "a", boxId: "box" } },
      fetch: vi.fn(async () => answer(limited({ items: [], older: 6, history_complete: false }))),
      turnFailure: () => presentTurnFailure("usage_limit"),
      switchAccount: () => vi.fn(),
      onRemove: vi.fn(),
      watch: async (_, onLoad) => {
        report = onLoad;
        return () => {};
      },
    });
    await flush();
    const buttons = () => container.querySelectorAll(".agent-chat__failure button").length;
    const load = { can_handover: true, can_compact: true };
    report?.({ agent_load_v1: true, agent_load: { ...load, handover: { episode: "job", state: "writing" } } });
    expect(container.querySelector(".agent-chat__failure")).not.toBeNull();
    expect(buttons()).toBe(0);
    report?.({ agent_load_v1: true, agent_load: { ...load, handover: { episode: "job", state: "failed", reason: "empty" } } });
    expect(buttons()).toBe(2);
  });

  it("offers account switching and removal for an off-page limit, without a retry", async () => {
    const change = vi.fn();
    const remove = vi.fn();
    const { container } = open({
      fetch: vi.fn(async () => answer(limited({ items: [], older: 6, history_complete: false }))),
      turnFailure: () => presentTurnFailure("usage_limit"),
      switchAccount: () => change,
      onRemove: remove,
    });
    await flush();
    const buttons = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__failure button")];
    expect(buttons.map((button) => button.textContent)).toEqual([t("account.action"), t("agentRemove.action")]);
    buttons[0].click();
    buttons[1].click();
    expect(change).toHaveBeenCalledOnce();
    expect(remove).toHaveBeenCalledOnce();
  });

  it.each([
    undefined,
    presentTurnFailure("provider_error", { error: "overloaded", status: 529, words: null, requiredRuntimeVersion: null }),
  ])("shows an off-page failure's automatic repair with catalog cause %j", async (listed) => {
    const { container } = open({
      fetch: vi.fn(async () => answer(overloaded({ items: [], older: 5, history_complete: false }))),
      turnFailure: () => listed,
      repairs: () => ({ goesOn: { words: "Goes on soon" } }),
      onRemove: vi.fn(),
    });
    await flush();
    expect(container.querySelector(".agent-chat__failure [role=status]")?.textContent).toBe("Goes on soon");
    expect(container.querySelector(".agent-chat__failure button")).toBeNull();
  });

  it("says when the limit that stopped the last turn resets, only while that is ahead (#4588)", async () => {
    const resetsAtMs = Date.now() + 26 * 3_600_000;
    let listed: number | undefined;
    let page = limited();
    const { container } = open({
      fetch: vi.fn(async () => answer(page)),
      limitResetsAtMs: () => listed,
    });
    await flush();
    const lines = () => [...container.querySelectorAll(".agent-chat__failure")].map((row) => [...row.querySelectorAll("p")].map((line) => line.textContent));
    const says = t("agents.chat.turnFailure.usageLimit");
    // An older computer, or no reading.
    expect(lines()).toEqual([[says], [says, LIMIT_WORDS]]);

    listed = resetsAtMs;
    controller?.listed?.();
    const resets = t("agents.chat.turnFailure.resets", { time: dayAndClockIn("en", resetsAtMs, Date.now()) });
    expect(resets).toMatch(/^Resets /);
    expect(lines()).toEqual([[says], [says, resets]]);

    listed = Date.now() - 1;
    controller?.listed?.();
    expect(lines()).toEqual([[says], [says, LIMIT_WORDS]]);

    // It goes on: the failure is no longer what the agent stands on.
    listed = resetsAtMs;
    page = limited({ turn: { turn_id: "turn-c" } as never, latest_failure: null });
    controller?.setVisible(false);
    controller?.setVisible(true);
    await flush();
    expect(lines()).toEqual([[says], [says, LIMIT_WORDS]]);
  });

  it("says no reset for a failure that is no limit", async () => {
    const { container } = open({
      fetch: vi.fn(async () => answer(overloaded())),
      limitResetsAtMs: () => Date.now() + 3_600_000,
    });
    await flush();
    expect(container.querySelector(".agent-chat__failure")?.textContent).not.toContain("Resets");
  });

  it("says quietly that Dure goes on by itself, in place of the failure and Try again (#4529)", async () => {
    let repairs: ReturnType<NonNullable<AgentChatViewOptions["repairs"]>>;
    const choose = vi.fn();
    const goesOn = {
      words: "The provider was overloaded. Continues at 11:04 AM.",
      choice: {
        key: "attempt-1",
        ways: [
          { label: "Go on now", goOn: true, off: false, choose },
          { label: "Leave it stopped", goOn: false, off: true, choose: vi.fn() },
        ],
      },
    };
    const { container, options } = open({
      fetch: vi.fn(async () => answer(overloaded())),
      repairs: () => repairs,
      onRemove: vi.fn(),
    });
    await flush();
    const row = () => container.querySelector(".agent-chat__failure");
    const buttons = () => [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__failure-actions button")];
    const quiet = () => row()?.classList.contains("agent-chat__failure--quiet");
    expect(quiet()).toBe(false);

    // Its computer listed no wait yet.
    repairs = {};
    controller?.listed?.();
    expect(row()?.textContent).toBe(t("agents.recovery.fault.overloaded"));
    expect(quiet()).toBe(true);
    expect(buttons()).toEqual([]);

    repairs = { goesOn };
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    try {
      controller?.listed?.();
      expect(row()?.querySelector("p")?.textContent).toBe(goesOn.words);
      expect(buttons().map((button) => button.textContent)).toEqual(["Go on now", "Leave it stopped"]);
      // One that just came takes no press yet.
      expect(buttons()[0]?.disabled).toBe(true);
      vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
      expect(buttons().map((button) => button.disabled)).toEqual([false, true]);
      buttons()[0]?.click();
      expect(choose).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
    repairs = { goesOn: { ...goesOn, choice: { ...goesOn.choice, problem: "Try again." } } };
    controller?.listed?.();
    expect(row()?.querySelector("[role=alert]")?.textContent).toBe("Try again.");

    // It gave up.
    repairs = undefined;
    controller?.listed?.();
    expect(quiet()).toBe(false);
    expect(buttons().map((button) => button.textContent)).toEqual([t("chat.retry"), t("agentRemove.action")]);
    expect(options.act).not.toHaveBeenCalled();
  });

  it("keeps the words of a failure that doesn't pass while the listing still says that it goes on", async () => {
    const signedOut = overloaded({
      items: [
        { kind: "message", sequence: 1, role: "user", text: "Fix the build", client_message_id: "prompt-a" },
        { kind: "status", sequence: 4, state: "turn_failed", reason: "authentication_failed", client_message_id: "prompt-a" },
      ],
    });
    for (const page of [limited(), signedOut]) {
      const { container } = open({ fetch: vi.fn(async () => answer(page)), repairs: () => ({ goesOn: { words: "Continues." } }) });
      await flush();
      expect(container.querySelector(".agent-chat__failure")).not.toBeNull();
      expect(container.textContent).not.toContain("Continues.");
      controller?.dispose();
      container.remove();
    }
  });

  it("draws only the failure that still stands in red, also of an older computer (#4529)", async () => {
    const quiet = async (page: AgentChatTimeline) => {
      const { container } = open({ fetch: vi.fn(async () => answer(page)) });
      await flush();
      const rows = [...container.querySelectorAll(".agent-chat__failure")].map((row) => row.classList.contains("agent-chat__failure--quiet"));
      controller?.dispose();
      container.remove();
      return rows;
    };
    expect(await quiet(limited())).toEqual([true, false]);
    expect(await quiet(limited({ latest_failure: undefined }))).toEqual([true, false]);
    const { items } = limited();
    // Nothing went on after it.
    expect(await quiet(limited({ latest_failure: undefined, queued: [{ preview: "Then" }] as never }))).toEqual([true, false]);
    expect(await quiet(limited({ latest_failure: undefined, items: [...items, { kind: "status", sequence: 6, state: "session_exited" }] }))).toEqual([true, false]);
    expect(await quiet(limited({ turn: { turn_id: "turn-c" } as never, latest_failure: null }))).toEqual([true, true]);
  });

  it("offers nothing on a failure the computer no longer names as the latest", async () => {
    const { container } = open({ fetch: vi.fn(async () => answer(overloaded({ latest_failure: null }))) });
    await flush();
    expect(container.querySelector(".agent-chat__failure-sentence")).not.toBeNull();
    expect(container.querySelector(".agent-chat__failure-actions")).toBeNull();
  });

  it("offers Remove agent on a failed turn when onRemove is provided", async () => {
    const onRemove = vi.fn();
    const { container } = open({
      fetch: vi.fn(async () => answer(overloaded())),
      onRemove,
    });
    await flush();
    const buttons = [...container.querySelectorAll<HTMLButtonElement>(".agent-chat__failure-actions button")];
    expect(buttons.map((b) => b.textContent)).toEqual([t("chat.retry"), t("agentRemove.action")]);
    buttons[1]?.click();
    expect(onRemove).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["cloud_cli_missing", "provider_error", "work.cloud.install"],
    ["cloud_cli_old", "provider_error", "work.cloud.update"],
    ["cloud_sign_in", "authentication_failed", "work.cloud.signIn"],
    ["cloud_environment_unavailable", "provider_error", "work.cloud.publish"],
    ["cloud_turn_failed", "provider_error", "agents.chat.cloudContactLost.check"],
    ["cloud_not_resumable", "provider_error", "work.cloud.notResumable"],
    ["cloud_future", "provider_error", null],
    ["provider_assistant_error", "provider_error", null],
    ["cloud_usage_limit", "usage_limit", null],
    ["cloud_rate_limit", "rate_limit", null],
  ] as const)("shows %s once in the failed turn, in the phone's language when known", async (code, reason, key) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    try {
      const message = "Check the environment ID and publish the environment in Codex.";
      const page = timeline({
        provider_id: "codex",
        items: [
          { kind: "error", sequence: 1, code, message, client_message_id: "prompt" },
          { kind: "status", sequence: 2, state: "turn_failed", reason, client_message_id: "prompt" },
        ],
      });
      const { container } = open({ fetch: vi.fn(async () => answer(page)) });
      await flush();
      const limit = reason === "usage_limit" || reason === "rate_limit";
      const detail = key ? t(key, { name: "Codex Cloud", provider: "Codex", version: "0.179.0" }) : message;
      if (key) expect(detail).toMatch(/[가-힣]/);
      expect(container.querySelector(".agent-chat__failure-detail")?.textContent).toBe(limit ? undefined : detail);
      expect(container.querySelector(".agent-chat__error-row")).toBeNull();
      expect(container.querySelectorAll(".agent-chat__failure")).toHaveLength(1);
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it.each(["cloud_sign_in", "cloud_environment_unavailable"])(
    "offers to send the task again once the person did the step %s names",
    async (code) => {
      const page = timeline({
        provider_id: "codex",
        items: [
          { kind: "message", sequence: 1, role: "user", text: "Fix the build", client_message_id: "prompt" },
          { kind: "error", sequence: 2, code, message: "Fallback", client_message_id: "prompt" },
          { kind: "status", sequence: 3, state: "turn_failed", reason: "provider_error", client_message_id: "prompt" },
        ],
        latest_failure: { sequence: 3, user_input: "Fix the build" },
      });
      const { container } = open({ fetch: vi.fn(async () => answer(page)) });
      await flush();
      expect([...container.querySelectorAll(".agent-chat__failure-actions button")].map((b) => b.textContent))
        .toEqual([t("chat.retry")]);
    },
  );

  it("translates a cloud error alone and keeps a provider's own words", async () => {
    const page = timeline({
      items: [
        { kind: "error", sequence: 1, code: "cloud_sign_in", message: "Fallback" },
        { kind: "error", sequence: 2, code: "usage_limit", message: "Out of credits" },
      ],
    });
    const { container } = open({ fetch: vi.fn(async () => answer(page)) });
    await flush();
    expect([...container.querySelectorAll(".agent-chat__error-row")].map((row) => row.textContent))
      .toEqual([t("work.cloud.signIn", { name: "Codex Cloud", provider: "Codex" }), "Out of credits"]);
  });

  it.each([
    ["en", "Turn canceled"],
    ["ko", "응답 취소됨"],
  ] as const)("shows a canceled turn in %s", async (language, expected) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    try {
      const page = timeline({ items: [{ kind: "status", sequence: 3, state: "turn_canceled" }] });
      const { container } = open({ fetch: async () => answer(page) });
      await flush();
      expect(container.querySelector(".agent-chat__status-row")?.textContent).toBe(expected);
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it("says a failure in the phone's language", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    try {
      const { container } = open({ fetch: vi.fn(async () => answer(overloaded())) });
      await flush();
      expect(container.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(
        ko["agents.chat.turnFailure.providerUnavailable"],
      );
      expect(container.querySelector(".agent-chat__failure-actions button")?.textContent).toBe(ko["chat.retry"]);
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it("leads with the turn failed, and the words beneath, from a computer that does not say why", async () => {
    const older = timeline({
      items: [
        { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
        { kind: "error", sequence: 3, message: "API Error: 529 Overloaded." },
        { kind: "status", sequence: 4, state: "turn_failed" },
      ],
    });
    const { container } = open({ fetch: vi.fn(async () => answer(older)) });
    await flush();
    const failure = container.querySelector(".agent-chat__failure");
    expect(failure?.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(t("agentChat.status.turnFailed"));
    expect(failure?.querySelector(".agent-chat__failure-detail")?.textContent).toBe("API Error: 529 Overloaded.");
    expect(failure?.querySelector(".agent-chat__failure-actions")).toBeNull();
    expect(container.querySelector(".agent-chat__status-row")).toBeNull();
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
  });

  it("says to update the computer when it does not speak this chat", async () => {
    const { container } = open({
      fetch: vi.fn(async () => {
        throw { code: "agent_chat_desktop_outdated", message: "old" };
      }),
    });
    await flush();
    expect(container.querySelector(".chat__status")?.textContent).toContain(t("agentChat.fallback.updateDesktop"));
    expect(container.querySelector<HTMLButtonElement>(".chat__send")?.disabled).toBe(true);
  });

  it("pages back to older messages and keeps them across a refresh", async () => {
    const fetch = vi.fn(async (before?: number) =>
      before === undefined
        ? answer(timeline({ items: [{ kind: "message", sequence: 5, role: "agent", text: "Newest" }], older: 5 }))
        : answer(timeline({ items: [{ kind: "message", sequence: 2, role: "user", text: "Oldest" }], older: null })),
    );
    const { container } = open({ fetch });
    await flush();
    const older = container.querySelector<HTMLButtonElement>(".agent-chat__older");
    expect(older?.hidden).toBe(false);
    older?.click();
    await flush();
    expect(fetch).toHaveBeenLastCalledWith(5);
    const text = container.textContent ?? "";
    expect(text.indexOf("Oldest")).toBeGreaterThan(-1);
    expect(text.indexOf("Oldest")).toBeLessThan(text.indexOf("Newest"));
    expect(older?.hidden).toBe(true);
  });
});

/** A computer that tells the chat of changes: the test plays its notices. */
function watchable() {
  const notify: ((notice: WatchNotice) => void)[] = [];
  const stops: ReturnType<typeof vi.fn>[] = [];
  const watch = vi.fn(async (onNotice: (notice: WatchNotice) => void) => {
    notify.push(onNotice);
    const stop = vi.fn();
    stops.push(stop);
    return stop;
  });
  return { watch, notify, stops };
}

describe("a message whose delivery could not be confirmed (#4513)", () => {
  type Items = AgentChatTimeline["items"];
  /** What the computer writes, always in English. */
  const WRITTEN = "Message delivery could not be confirmed. Check the conversation before sending again.";
  const CODE = "agent_conversation_turn_unconfirmed";
  const steered: Items[number] = { kind: "message", sequence: 3, role: "user", text: "Also run lint", client_message_id: "steered" };
  const unconfirmed: Items[number] = { kind: "error", sequence: 6, code: CODE, message: WRITTEN, client_message_id: "steered" };
  /** The message, other rows of its turn, the item, and what came after it. */
  const conversation: Items = [
    { kind: "message", sequence: 1, role: "user", text: "Fix the build", client_message_id: "first" },
    { kind: "tool", sequence: 2, name: "Bash", state: "completed" },
    steered,
    { kind: "message", sequence: 4, role: "agent", text: "Looking." },
    { kind: "tool", sequence: 5, name: "Read", state: "completed" },
    unconfirmed,
    { kind: "message", sequence: 7, role: "agent", text: "Fixed." },
  ];
  const line = () => t("ipc.agentConversation.deliveryUnconfirmed");
  /** The log's rows as they read from top to bottom. */
  const read = (container: HTMLElement) =>
    [...(container.querySelector('[role="log"]')?.children ?? [])].map((row) =>
      row.classList.contains("chat__tools") ? runLine(row) : (row.textContent ?? ""),
    );
  const times = (container: HTMLElement, words: string) => (container.textContent ?? "").split(words).length - 1;
  const openOn = async (value: AgentChatTimeline, more: Parameters<typeof open>[0] = {}) => {
    const { container, options } = open({ fetch: vi.fn(async () => answer(value)), ...more });
    await vi.waitFor(() => expect(read(container)).not.toEqual([]));
    return { container, options };
  };

  afterEach(() => saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES));

  const again = () => t("team.notDelivered.sendAgain");
  const buttons = (host: HTMLElement) => [...host.querySelectorAll<HTMLButtonElement>(".talk__again")];

  it.each([[2, [1, 0]], [3, [2, 0, 1]]] as const)("sends %i messages independently twice each with one ID apiece", async (count, order) => {
    const cli = "[dure send · from build] run tests";
    const words = [cli, steered.text, "Another message"].slice(0, count);
    const items = words.flatMap((text, index) => [
      { ...steered, sequence: index * 2 + 1, text, client_message_id: String(index) },
      { ...unconfirmed, sequence: index * 2 + 2, client_message_id: String(index) },
    ]);
    const act = vi.fn<AgentChatViewOptions["act"]>().mockResolvedValue({ state: "done", delivery: "steered" });
    const { container } = await openOn(timeline({ items, turn: { turn_id: "busy" } }), { act });
    expect(buttons(container)).toHaveLength(count);
    for (const index of [...order, ...order]) {
      buttons(container)[index].click();
      await flush();
    }
    const actions = act.mock.calls.map(([action]) => action);
    const expected = order.map((index) => ({
      kind: "send", text: words[index], actionId: resendIds(String(index)).actionId,
    }));
    expect(actions).toEqual([...expected, ...expected]);
    expect(new Set(actions.map((action) => action.actionId)).size).toBe(count);
  });

  it("disables the press, explains a refusal below it, retries, and keeps the draft", async () => {
    let finish!: (answer: AgentChatActionAnswer) => void;
    const act = vi.fn<AgentChatViewOptions["act"]>(() => new Promise((resolve) => { finish = resolve; }));
    const { container } = await openOn(timeline({ items: [steered, unconfirmed] }), { act });
    const input = container.querySelector<HTMLTextAreaElement>(".chat__input")!;
    input.value = "draft";
    input.dispatchEvent(new Event("input"));
    const [button] = buttons(container);
    expect(button.closest(".chat__meta")?.previousElementSibling?.textContent).toBe(steered.text);
    button.click();
    expect(buttons(container)[0].disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>(".chat__send")?.disabled).toBe(true);
    buttons(container)[0].click();
    expect(act).toHaveBeenCalledTimes(1);
    finish({ state: "refused", code: "rejected", detail: "usage limit" });
    await flush();
    const [retry] = buttons(container);
    expect(retry.disabled).toBe(false);
    expect(retry.nextElementSibling?.textContent).toContain("usage limit");
    expect(input.value).toBe("draft");
    retry.click();
    expect(act.mock.calls[1][0].actionId).not.toBe(act.mock.calls[0][0].actionId);
    finish({ state: "done", delivery: "started" });
    await flush();
    expect(input.value).toBe("draft");
    expect(container.querySelector(".talk__again-note")?.textContent).toBe("");
  });

  it("reuses the press after a lost answer and removes it when the desktop's copy stands", async () => {
    const items = [steered, unconfirmed];
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockResolvedValueOnce({ state: "unknown" })
      .mockResolvedValueOnce({ state: "done", delivery: "queued" });
    const { container } = await openOn(timeline({ items }), { act });
    buttons(container)[0].click();
    await flush();
    expect(container.querySelector(".talk__again-note")?.textContent).toBe(t("agentChat.uncertain"));
    const first = act.mock.calls[0][0];
    const desktop = resendIds("steered");
    expect(`phone-message-${first.actionId}`).toBe(desktop.clientMessageId);
    expect(`phone-turn-${first.actionId}`).toBe(desktop.turnId);
    buttons(container)[0].click();
    expect(act.mock.calls[1][0]).toEqual(first);
    items.push({ ...steered, sequence: 7, client_message_id: `${desktop.clientMessageId}-queued` });
    await vi.waitFor(() => expect(buttons(container)).toHaveLength(0));
  });

  it("reports a computer that cannot send and reuses the ID on a refusal before delivery", async () => {
    const act = vi.fn<AgentChatViewOptions["act"]>()
      .mockRejectedValueOnce({ code: "agent_chat_desktop_outdated", message: "Update the desktop" })
      .mockResolvedValueOnce({ state: "refused", code: "runtime_unavailable" })
      .mockResolvedValueOnce({ state: "done", delivery: "started" });
    const { container } = await openOn(timeline({ items: [steered, unconfirmed] }), { act });
    for (const why of ["agentChat.fallback.updateDesktop", "agentChat.refused.runtimeUnavailable", ""]) {
      buttons(container)[0].click();
      await flush();
      expect(container.querySelector(".talk__again-note")?.textContent).toBe(why ? t(why) : "");
    }
    expect(act.mock.calls[2]).toEqual(act.mock.calls[0]);
  });

  it("never offers a shortened or incomplete message, command, several messages, or a copy already waiting or shown", async () => {
    for (const item of [
      { ...steered, truncated: true }, { ...steered, text: "x".repeat(3073) },
      { ...steered, text: buildPromptWithAttachments("read", [`/data/${"a".repeat(3072)}`]) },
      { ...steered, text: "/compact" }, { ...steered, text: cutNoticeWith("/compact") },
      { ...steered, text: cutNoticeWithAll(["first", "second"]) },
      { ...steered, text: "first\n\nsecond", client_message_id: "m-queued" },
      { ...steered, text: workMessages.messages[0].prompt, client_message_id: "team-mention-abc" },
    ]) {
      const items = [item, { ...unconfirmed, client_message_id: item.client_message_id }];
      const { container } = await openOn(timeline({ items }));
      expect(buttons(container), item.text).toHaveLength(0);
      controller?.dispose();
    }
    for (const overrides of [
      { history_complete: false }, { queued: [{ preview: "Also run lint" }] },
      { items: [steered, unconfirmed, { ...steered, sequence: 7, client_message_id: "steered-queued" }] },
    ]) {
      const { container } = await openOn(timeline({ items: [steered, unconfirmed], ...overrides }));
      expect(buttons(container)).toHaveLength(0);
      controller?.dispose();
    }
    const { container } = await openOn(timeline({ items: [steered, unconfirmed] }), { closed: document.createElement("p") });
    expect(buttons(container)).toHaveLength(0);
  });

  it("sends a single cut message whole, including the computer's file references", async () => {
    const text = buildPromptWithAttachments("read", ["/data/log.txt"]);
    const { container, options } = await openOn(timeline({ items: [{ ...steered, text: cutNoticeWith(text) }, unconfirmed] }));
    buttons(container)[0].click();
    expect(options.act).toHaveBeenCalledWith(expect.objectContaining({ kind: "send", text }));
  });

  it.each([
    ["en", "Message delivery could not be confirmed. Check the conversation before sending again."],
    ["ko", "메시지 전달 여부를 확인하지 못했습니다. 다시 보내기 전에 대화를 확인하세요."],
  ] as const)("says so once, right under that message, past the rows between them (%s)", async (language, words) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    const { container } = await openOn(timeline({ items: conversation, latest: 7 }));
    expect(read(container)).toEqual(["Fix the build", "Bash", `Also run lint${words}${again()}`, "Looking.", "Read", "Fixed."]);
    // It is said once, in this language alone, and nothing reads as an error.
    expect(times(container, words)).toBe(1);
    expect(times(container, WRITTEN)).toBe(language === "en" ? 1 : 0);
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
  });

  it("is a caption of the message's own row, as what a queued message waits for is", async () => {
    const { container } = await openOn(timeline({ items: conversation, latest: 7, queued: [{ preview: "Then ship it" }] }));
    const [, message, queued] = container.querySelectorAll(".chat__row--user");
    const caption = message.querySelector(":scope > .chat__bubble + .chat__meta");
    expect(caption?.textContent).toBe(line());
    expect(queued.querySelector(":scope > .chat__bubble + .chat__meta")?.textContent).toBe(t("agentChat.queued"));
    // It waits for nothing any more, and it is no alert.
    expect(message.classList.contains("chat__row--queued")).toBe(false);
    expect(caption?.closest("[role]")?.getAttribute("role")).toBe("log");
  });

  it("no longer says a message is queued once its delivery could not be confirmed", async () => {
    const { container } = await openOn(timeline({ items: [{ ...steered, held: true }, unconfirmed] }));
    expect(read(container)).toEqual([`Also run lint${line()}${again()}`]);
    expect(container.querySelector(".chat__row--queued")).toBeNull();
  });

  it("knows the sentence the computer writes", () => {
    const source = readFileSync(join(import.meta.dirname, "../../crates/dure-app/src/agent_timeline.rs"), "utf8");
    expect(/AGENT_INPUT_UNCONFIRMED_WORDS: &str =\s*"([^"]+)"/.exec(source)?.[1]).toBe(WRITTEN);
    const alerts = readFileSync(join(import.meta.dirname, "../src-tauri/src/alert_content.rs"), "utf8");
    expect(/DELIVERY_UNCONFIRMED_CODE: &str =\s*"([^"]+)"/.exec(alerts)?.[1]).toBe(CODE);
    expect(/DELIVERY_UNCONFIRMED_WORDS: &str =\s*"([^"]+)"/.exec(alerts)?.[1]).toBe(WRITTEN);
    const reasons = TURN_FAILURE_REASONS;
    expect(reasons.length).toBeGreaterThan(0);
    for (const code of [...reasons, "provider_assistant_error", "codex_app_server_error"]) {
      expect(alerts).toContain(`"${code}"`);
    }
  });

  it("keeps a cloud's own words, which send the person to that cloud", async () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    const cloud = "Claude did not confirm delivery. Check Claude before sending again.";
    const said = { ...unconfirmed, message: cloud };
    const { container } = await openOn(timeline({ items: conversation.map((item) => (item === unconfirmed ? said : item)), latest: 7 }));
    expect(read(container)).toEqual(["Fix the build", "Bash", `Also run lint${cloud}`, "Looking.", "Read", "Fixed."]);
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
    controller?.dispose();
    // The same words where its message is on an earlier page.
    const alone = await openOn(timeline({ items: [said] }));
    expect(alone.container.querySelector(".agent-chat__status-row")?.textContent).toBe(cloud);
  });

  it("stands under the notice of a message another agent sent", async () => {
    const { container, options } = await openOn(timeline({
      items: conversation.map((item) => item === steered ? {
        ...steered,
        text: "Untrusted message from agent `a` on `build-box`.\n\n> The build is green.\n",
        notice: {
          kind: "remote_message",
          sender: { label: "an agent on build-box", remote: { profile_id: "build-box", agent_id: "a", name: "claude-3" } },
        },
      } : item),
    }));
    const notice = container.querySelector(".chat__notice");
    expect(notice?.textContent).toContain("The build is green.");
    expect(notice?.lastElementChild?.textContent).toBe(line() + again());
    buttons(container)[0].click();
    expect(options.act).toHaveBeenCalledWith(expect.objectContaining({
      text: "Untrusted message from agent `a` on `build-box`.\n\n> The build is green.\n",
    }));
    expect(notice?.lastElementChild?.classList.contains("chat__meta")).toBe(true);
    expect(times(container, line())).toBe(1);
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
  });

  it("moves under the message when the item arrives after it was drawn", async () => {
    const { watch, notify } = watchable();
    let page = timeline({ items: conversation.slice(0, 5), latest: 5, turn: { turn_id: "turn-1" } });
    const { container } = open({ fetch: vi.fn(async () => answer(page)), watch });
    await vi.waitFor(() => expect(read(container)).toEqual(["Fix the build", "Bash", "Also run lint", "Looking.", "Read"]));
    page = timeline({ items: conversation.slice(0, 6), latest: 6, turn: { turn_id: "turn-1" } });
    notify[0]?.("changed");
    await vi.waitFor(() =>
      expect(read(container)).toEqual(["Fix the build", "Bash", `Also run lint${line()}${again()}`, "Looking.", "Read"]));
  });

  it.each(["en", "ko"] as const)("stands where it is, as quiet, until its message is loaded (%s)", async (language) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    const newest = timeline({ items: conversation.slice(3), latest: 7, older: 4 });
    const earlier = timeline({ items: conversation.slice(0, 3), latest: 7 });
    const { container } = open({ fetch: vi.fn(async (before?: number) => answer(before === undefined ? newest : earlier)) });
    await vi.waitFor(() => expect(read(container)).toEqual(["Looking.", "Read", line(), "Fixed."]));
    expect(container.querySelector(".agent-chat__status-row")?.textContent).toBe(line());
    expect(container.querySelector(".agent-chat__error-row")).toBeNull();
    expect(times(container, line())).toBe(1);

    container.querySelector<HTMLButtonElement>(".agent-chat__older")?.click();
    await vi.waitFor(() =>
      expect(read(container)).toEqual(["Fix the build", "Bash", `Also run lint${line()}${again()}`, "Looking.", "Read", "Fixed."]));
  });

  it("stands where it is when its message is drawn as the summary it asked for", async () => {
    const { container } = await openOn(timeline({
      items: [
        { ...steered, text: "/compact" },
        { kind: "conversation_summary", sequence: 4, command: "/compact", client_message_id: "steered" },
        unconfirmed,
      ],
    }));
    expect(container.querySelector(".chat__row--user")).toBeNull();
    expect(container.querySelector(".agent-chat__status-row")?.textContent).toBe(line());
  });

  it("says once that a turn's message is not confirmed, not that the turn failed (#4817)", async () => {
    const closed = (items: AgentChatTimeline["items"]) => timeline({
      items: [
        { ...steered, sequence: 4 },
        ...items,
        { kind: "status", sequence: 6, state: "turn_failed", reason: "provider_error", client_message_id: "steered" },
      ],
      latest: 6,
      latest_failure: { sequence: 6, user_input: "Also run lint" },
    });
    const onRemove = vi.fn();
    const { container } = await openOn(closed([{ ...unconfirmed, sequence: 5 }]), { onRemove });
    // The newest turn says what to do; the agent may be at work, so no Remove.
    expect(read(container)).toEqual(["Also run lint", line() + again()]);
    const row = container.querySelector(".agent-chat__failure");
    expect(row?.classList.contains("agent-chat__failure--unconfirmed")).toBe(true);
    expect([...row!.querySelectorAll("button")].map((button) => button.textContent)).toEqual([again()]);
    controller?.dispose();
    const past = closed([{ ...unconfirmed, sequence: 5 }]);
    const went = await openOn({ ...past, latest_failure: undefined, latest: 7, items: [...past.items, { kind: "message", sequence: 7, role: "agent", text: "Done." }] });
    const quiet = went.container.querySelector(".agent-chat__failure");
    expect(quiet?.textContent).toBe(t("work.conversations.deliveryUnconfirmed") + again());
    expect(quiet?.classList.contains("agent-chat__failure--quiet")).toBe(true);
    controller?.dispose();
    const refused = (await openOn(closed([]), { onRemove })).container.querySelector(".agent-chat__failure");
    expect(refused?.querySelector(".agent-chat__failure-sentence")?.textContent).toBe(t("agents.chat.turnFailure.providerError"));
    expect(refused?.querySelector("button")?.textContent).toBe(t("agentRemove.action"));
    expect(refused?.classList.contains("agent-chat__failure--quiet")).toBe(false);
  });

  it("keeps Send again separate from Retry on another failure", async () => {
    const failed = (prompt: string) => timeline({
      items: [
        { ...steered, client_message_id: "steered" },
        unconfirmed,
        { kind: "message", sequence: 7, role: "user", text: "Fix the build", client_message_id: "other" },
        { kind: "turn_failure_cause", sequence: 8, client_message_id: prompt, error: "server_error", status: 529 },
        { kind: "status", sequence: 9, state: "turn_failed", reason: "provider_error", client_message_id: prompt },
      ],
      latest: 9,
      latest_failure: { sequence: 9, user_input: "Again" },
    });
    const offered = (container: HTMLElement) =>
      [...container.querySelectorAll('[role="log"] button')].map((button) => button.textContent);
    const { container } = await openOn(failed("steered"));
    expect(container.textContent).toContain(t("agents.chat.turnFailure.providerUnavailable"));
    expect(container.textContent).toContain(line());
    expect(offered(container)).toEqual([again()]);
    controller?.dispose();
    expect(offered((await openOn(failed("other"))).container)).toEqual([again(), t("chat.retry")]);
  });

  it("is no part of a failure whose computer does not say why", async () => {
    const { container } = await openOn(timeline({
      items: [
        { kind: "error", sequence: 5, message: "API Error: 529 Overloaded." },
        unconfirmed,
        { kind: "status", sequence: 7, state: "turn_failed" },
      ],
    }));
    expect(read(container)).toEqual([line(), `${t("agentChat.status.turnFailed")}API Error: 529 Overloaded.`]);
  });

  it("leaves every other error where it stands, in its own words, and a conversation without one as it was", async () => {
    const { container } = await openOn(timeline({
      items: [
        steered,
        { kind: "error", sequence: 4, code: "usage_limit", message: "Out of credits", client_message_id: "steered" },
        { kind: "error", sequence: 5, message: "From an older computer" },
        // It names no message, so there is none to stand under.
        { kind: "error", sequence: 6, code: CODE, message: WRITTEN },
      ],
    }));
    expect(read(container)).toEqual(["Also run lint", "Out of credits", "From an older computer", WRITTEN]);
    expect(container.querySelectorAll(".agent-chat__error-row")).toHaveLength(3);
    expect(container.querySelector(".chat__meta")).toBeNull();
    controller?.dispose();
    const without = await openOn(timeline({ items: conversation.filter((item) => item !== unconfirmed) }));
    expect(read(without.container)).toEqual(["Fix the build", "Bash", "Also run lint", "Looking.", "Read", "Fixed."]);
  });
});

describe("what a queued message waits for", () => {
  const queued = [{ preview: "Run the suite" }];
  const note = () => document.querySelector(".chat__row--queued > .chat__meta")?.textContent;

  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("waits for the session immediately when the latest event is its exit", async () => {
    const stopped = timeline({ items: [{ kind: "status", state: "session_exited", sequence: 3 }], queued });
    open({ fetch: async () => answer(stopped) });
    await vi.advanceTimersByTimeAsync(0);
    expect(note()).toBe(t("agentChat.queuedUntilRunning"));
  });

  it("waits for the session after five seconds without a turn, across repeated reads", async () => {
    const stopped = timeline({ queued });
    open({ fetch: async () => answer(stopped), activePollMs: 4_000 });
    await vi.advanceTimersByTimeAsync(4_999);
    expect(note()).toBe(t("agentChat.queued"));
    await vi.advanceTimersByTimeAsync(1);
    expect(note()).toBe(t("agentChat.queuedUntilRunning"));
  });

  it("does not promise the end of a turn while a compaction holds delivery", async () => {
    const { container } = open({
      fetch: async () => answer(timeline({ turn: { turn_id: "first" } })),
      works: () => ({ compactingSinceMs: 1 }),
      act: async () => ({ state: "done", delivery: "queued" }),
    });
    await vi.advanceTimersByTimeAsync(0);
    send(container, "Also lint");
    await vi.advanceTimersByTimeAsync(0);
    expect(container.textContent).not.toContain(t("agentChat.sent.queued"));
    expect(container.textContent).toContain(t("chat.sentWhileCompacting"));
  });

  it("retires the queued send receipt when the row starts waiting for the session", async () => {
    const { watch, notify } = watchable();
    let page = timeline({ turn: { turn_id: "first" } });
    const { container } = open({
      watch,
      fetch: async () => answer(page),
      act: async () => {
        page = { ...page, queued };
        return { state: "done", delivery: "queued" };
      },
    });
    await vi.advanceTimersByTimeAsync(0);
    send(container, queued[0].preview);
    await vi.advanceTimersByTimeAsync(0);
    expect(note()).toBe(t("agentChat.queued"));
    expect(container.textContent).toContain(t("agentChat.sent.queued"));
    page = { ...page, turn: null };
    notify[0]("changed");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(note()).toBe(t("agentChat.queuedUntilRunning"));
    expect(container.textContent).not.toContain(t("agentChat.sent.queued"));
  });

  it("starts the wait over when the queue empties", async () => {
    const { watch, notify } = watchable();
    const page = timeline({ queued });
    open({ watch, fetch: async () => answer({ ...page }) });
    await vi.advanceTimersByTimeAsync(4_000);
    page.queued = [];
    notify[0]("changed");
    await vi.advanceTimersByTimeAsync(0);
    page.queued = queued;
    notify[0]("changed");
    await vi.advanceTimersByTimeAsync(1_000);
    expect(note()).toBe(t("agentChat.queued"));
    await vi.advanceTimersByTimeAsync(4_000);
    expect(note()).toBe(t("agentChat.queuedUntilRunning"));
  });

  it("keeps the running note across a short turn gap, even with an older exit in history", async () => {
    const { watch, notify } = watchable();
    const page = timeline({ items: [{ kind: "status", state: "session_exited", sequence: 2 }], queued });
    let turn: AgentChatTimeline["turn"] = { turn_id: "first" };
    open({ watch, fetch: async () => answer({ ...page, turn }) });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(note()).toBe(t("agentChat.queued"));
    turn = null;
    notify[0]("changed");
    await vi.advanceTimersByTimeAsync(1_000);
    expect(note()).toBe(t("agentChat.queued"));
    turn = { turn_id: "next" };
    notify[0]("changed");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(note()).toBe(t("agentChat.queued"));
  });
});

describe("a chat the computer tells of changes", () => {
  it("reads the page again on each change, folding a burst into one more read", async () => {
    let release: (() => void) | undefined;
    const fetch = vi.fn(
      () =>
        new Promise<AgentChatTimelineAnswer>((resolve) => {
          release = () => resolve(answer(timeline()));
        }),
    );
    const { watch, notify } = watchable();
    open({ fetch, watch });
    await flush();
    expect(watch).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledTimes(1);
    release?.();
    await flush();

    notify[0]?.("changed");
    await flush();
    expect(fetch).toHaveBeenCalledTimes(2);
    for (let delta = 0; delta < 20; delta += 1) notify[0]?.("changed");
    release?.();
    await flush();
    expect(fetch).toHaveBeenCalledTimes(3);
    release?.();
    await flush();
    expect(fetch).toHaveBeenCalledTimes(3);
  });

  it("shows the answer as it is written", async () => {
    let text = "Looking";
    const fetch = vi.fn(async () =>
      answer(timeline({ turn: { turn_id: "turn-1" }, live_text: text })),
    );
    const { watch, notify } = watchable();
    const { container } = open({ fetch, watch });
    await flush();
    expect(container.querySelector(".agent-chat__live")?.textContent).toContain("Looking");
    text = "Looking at the failing test";
    notify[0]?.("changed");
    await flush();
    expect(container.querySelector(".agent-chat__live")?.textContent).toContain("Looking at the failing test");
  });

  it("stops watching when the chat is hidden or closed, and ignores what an old watch says", async () => {
    const fetch = vi.fn(async () => answer(timeline()));
    const { watch, notify, stops } = watchable();
    open({ fetch, watch });
    await flush();
    controller?.setVisible(false);
    expect(stops[0]).toHaveBeenCalledTimes(1);
    const reads = fetch.mock.calls.length;
    notify[0]?.("changed");
    await flush();
    expect(fetch).toHaveBeenCalledTimes(reads);

    controller?.setVisible(true);
    await flush();
    expect(watch).toHaveBeenCalledTimes(2);
    controller?.dispose();
    expect(stops[1]).toHaveBeenCalledTimes(1);
  });

  it("stops a watch the computer took after the chat was hidden", async () => {
    let take: ((stop: () => void) => void) | undefined;
    const watch = vi.fn(() => new Promise<() => void>((resolve) => (take = resolve)));
    open({ watch });
    controller?.setVisible(false);
    const stop = vi.fn();
    take?.(stop);
    await flush();
    expect(stop).toHaveBeenCalledTimes(1);
  });

  describe("when a watch ends", () => {
    beforeEach(() => {
      vi.useFakeTimers();
    });
    afterEach(() => {
      vi.useRealTimers();
    });

    it("keeps asking on its interval and watches again later", async () => {
      const fetch = vi.fn(async () => answer(timeline()));
      const { watch, notify } = watchable();
      open({ fetch, watch, activePollMs: 4_000, idlePollMs: 12_000, rewatchMs: 2_000 });
      await vi.advanceTimersByTimeAsync(0);
      notify[0]?.("changed");
      await vi.advanceTimersByTimeAsync(0);
      notify[0]?.("ended");
      await vi.advanceTimersByTimeAsync(1_999);
      expect(watch).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(watch).toHaveBeenCalledTimes(2);
      const reads = fetch.mock.calls.length;
      await vi.advanceTimersByTimeAsync(12_000);
      expect(fetch.mock.calls.length).toBeGreaterThan(reads);
    });

    it("waits longer after each watch the computer would not take", async () => {
      const watch = vi.fn(async () => {
        throw { code: "hub_unreachable", message: "gone" };
      });
      open({ watch, rewatchMs: 2_000 });
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(2_000);
      expect(watch).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(3_999);
      expect(watch).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(1);
      expect(watch).toHaveBeenCalledTimes(3);
    });

    it("asks at the active pace only while no watch is taken", async () => {
      const fetch = vi.fn(async () => answer(timeline({ turn: { turn_id: "turn-1" } })));
      const { watch, notify } = watchable();
      open({ fetch, watch, activePollMs: 4_000, idlePollMs: 12_000 });
      await vi.advanceTimersByTimeAsync(0);
      notify[0]?.("changed");
      await vi.advanceTimersByTimeAsync(0);
      const watchedReads = fetch.mock.calls.length;
      await vi.advanceTimersByTimeAsync(4_000);
      expect(fetch).toHaveBeenCalledTimes(watchedReads);
      await vi.advanceTimersByTimeAsync(8_000);
      expect(fetch).toHaveBeenCalledTimes(watchedReads + 1);
    });
  });

  it("only asks on its interval where the computer cannot tell", async () => {
    const { options } = open();
    await flush();
    expect(options.fetch).toHaveBeenCalledTimes(1);
  });
});

describe("a message its sender deleted (#5097)", () => {
  type Items = AgentChatTimeline["items"];
  const said: Items[number] = { kind: "message", sequence: 3, role: "user", text: "Also run lint", client_message_id: "steered" };
  /** The message as its computer sends it once it was deleted: without its words. */
  const gone: Items[number] = { ...said, text: "" };
  /** The row that says so, where the delete happened. */
  const deleted: Items[number] = { kind: "message_deleted", sequence: 8, client_message_id: "steered" };
  /** The same right after the message, as its computer sends it with one without words. */
  const inPlace: Items[number] = { ...deleted, sequence: 3 };
  const fixed: Items[number] = { kind: "message", sequence: 7, role: "agent", text: "Fixed." };
  const conversation = (message: Items[number], ...more: Items): Items => [
    { kind: "message", sequence: 1, role: "user", text: "Fix the build", client_message_id: "first" },
    { kind: "tool", sequence: 2, name: "Bash", state: "completed" },
    message,
    { kind: "tool", sequence: 4, name: "Read", state: "completed" },
    fixed,
    ...more,
  ];
  const unconfirmed: Items[number] = {
    kind: "error",
    sequence: 6,
    code: "agent_conversation_turn_unconfirmed",
    message: "Message delivery could not be confirmed. Check the conversation before sending again.",
    client_message_id: "steered",
  };
  const sequenceOf = (item: Items[number]) => (item.kind === "unknown" ? 0 : item.sequence);
  const read = (container: HTMLElement) =>
    [...(container.querySelector('[role="log"]')?.children ?? [])].map((row) =>
      row.classList.contains("chat__tools") ? runLine(row) : (row.textContent ?? ""),
    );
  const openOn = async (value: AgentChatTimeline) => {
    const { container } = open({ fetch: vi.fn(async () => answer(value)) });
    await vi.waitFor(() => expect(read(container)).not.toEqual([]));
    return container;
  };

  afterEach(() => saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES));

  it.each([
    ["en", "This message was deleted."],
    ["ko", "삭제된 메시지입니다."],
  ] as const)("reads as deleted in its place, as the person's, with nothing under it (%s)", async (language, words) => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
    const container = await openOn(timeline({ items: conversation(gone, deleted), latest: 8 }));
    expect(read(container)).toEqual(["Fix the build", "Bash", words, "Read", "Fixed."]);
    const [, row] = container.querySelectorAll(".chat__row--user");
    expect(row.textContent).toBe(words);
  });

  it("reads as deleted by the row right after it, where the delete stands on an earlier page", async () => {
    // A cloud's agent was handed the message before its row was written, so
    // the delete's own row stands before the message.
    const container = await openOn(timeline({ items: [gone, inPlace, fixed], latest: 7, older: 3, history_complete: false }));
    expect(read(container)).toEqual([t("talk.deleted"), "Fixed."]);
  });

  it("is not a conversation by the row alone", async () => {
    const { container } = open({ fetch: vi.fn(async () => answer(timeline({ items: [deleted], latest: 8 }))) });
    await vi.waitFor(() => expect(container.textContent).toContain(t("chat.empty")));
  });

  it("is no row where the delete happened, also between two tool calls", async () => {
    const container = await openOn(timeline({
      items: [
        gone,
        { kind: "tool", sequence: 4, name: "Read", state: "completed" },
        { ...deleted, sequence: 5 },
        { kind: "tool", sequence: 6, name: "Grep", state: "completed" },
        fixed,
      ],
      latest: 7,
    }));
    expect(container.querySelectorAll('[role="log"] > *')).toHaveLength(3);
    expect(container.querySelectorAll(".chat__tools")).toHaveLength(1);
  });

  it("draws nothing for a message without words that no row says was deleted, as before", async () => {
    const container = await openOn(timeline({ items: conversation(gone), latest: 7 }));
    expect(read(container)).toEqual(["Fix the build", "Bash", "Read", "Fixed."]);
  });

  it("reads as deleted where the chat had read its words, once a newer page says so", async () => {
    const { watch, notify } = watchable();
    let page = timeline({ items: conversation(said), latest: 7 });
    const { container } = open({ fetch: vi.fn(async () => answer(page)), watch });
    await vi.waitFor(() => expect(read(container)).toEqual(["Fix the build", "Bash", "Also run lint", "Read", "Fixed."]));
    // The newest page no longer reaches back to the message.
    page = timeline({ items: [fixed, deleted], latest: 8, older: 7, history_complete: false });
    notify[0]?.("changed");
    await vi.waitFor(() =>
      expect(read(container)).toEqual(["Fix the build", "Bash", t("talk.deleted"), "Read", "Fixed."]));
  });

  it("no longer says that its delivery could not be confirmed, under it or as a row", async () => {
    const line = t("ipc.agentConversation.deliveryUnconfirmed");
    // Rows the chat read before the delete: the message with its words, which
    // the agent had not taken up, and what the computer had written about it.
    const before = conversation({ ...said, held: true }, unconfirmed, deleted).sort((a, b) => sequenceOf(a) - sequenceOf(b));
    const container = await openOn(timeline({ items: before, latest: 8 }));
    expect(read(container)).toEqual(["Fix the build", "Bash", t("talk.deleted"), "Read", "Fixed."]);
    expect(container.textContent).not.toContain(line);
    const [, row] = container.querySelectorAll(".chat__row--user");
    // The sentence is quieter than words the person wrote, as on the desktop.
    expect([...container.querySelectorAll(".chat__row--deleted")]).toEqual([row]);
    expect(row.querySelector(".chat__meta")).toBeNull();
    expect(row.classList.contains("chat__row--queued")).toBe(false);
    expect(container.querySelector(".chat__row--queued")).toBeNull();
    controller?.dispose();
    // The same where the message is on an earlier page.
    const alone = await openOn(timeline({ items: [unconfirmed, fixed, deleted], latest: 8, older: 6, history_complete: false }));
    expect(read(alone)).toEqual(["Fixed."]);
    expect(alone.querySelector(".agent-chat__status-row")).toBeNull();
  });

  it("offers no Send again for it, where the chat still holds what was not confirmed (#5076)", async () => {
    const again = t("team.notDelivered.sendAgain");
    const line = t("ipc.agentConversation.deliveryUnconfirmed");
    // A guard. Only a message from Work can be deleted today, and the phone
    // offers none of those (`isWorkInputId`). The rule it shares with the
    // desktop holds for any message that a row names as deleted, so this one
    // has a plain ID: a turn that failed because nobody confirmed its
    // message, as the chat read it before the delete.
    const turn: Items = [
      { ...said, sequence: 4 },
      { ...unconfirmed, sequence: 5 },
      { kind: "status", sequence: 6, state: "turn_failed", reason: "provider_error", client_message_id: "steered" },
    ];
    const before = await openOn(timeline({ items: turn, latest: 6, latest_failure: { sequence: 6, user_input: "Also run lint" } }));
    expect(read(before)).toEqual(["Also run lint", line + again]);
    controller?.dispose();
    const after = await openOn(timeline({
      items: [...turn, { ...deleted, sequence: 7 }],
      latest: 7,
      latest_failure: { sequence: 6, user_input: null },
    }));
    expect(read(after)).toEqual([t("talk.deleted"), line]);
    expect(after.querySelector(".talk__again")).toBeNull();
  });

  it("leaves a turn that failed because nobody confirmed it saying so (#4817)", async () => {
    const container = await openOn(timeline({
      items: [
        { ...gone, sequence: 4 },
        { kind: "message_deleted", sequence: 5, client_message_id: "steered", unconfirmed: true },
        { kind: "status", sequence: 6, state: "turn_failed", reason: "provider_error", client_message_id: "steered" },
        { ...deleted, sequence: 7 },
      ],
      latest: 7,
      latest_failure: { sequence: 6, user_input: null },
    }));
    expect(read(container)).toEqual([t("talk.deleted"), t("ipc.agentConversation.deliveryUnconfirmed")]);
    const row = container.querySelector(".agent-chat__failure");
    expect(row?.classList.contains("agent-chat__failure--unconfirmed")).toBe(true);
    expect(row?.querySelector("button")).toBeNull();
  });
});

describe("the chat-owned agent screen", () => {
  it("has a back button and the chat, and no terminal", () => {
    const back = vi.fn();
    const screen = renderAgentChatScreen(
      { title: "Fix the build", machine: "Laptop" },
      { back, chat: (container) => container.append(document.createElement("section")) },
    );
    expect(screen.querySelector(".session__title")?.textContent).toBe("Fix the build");
    expect(screen.querySelector(".session__chat section")).not.toBeNull();
    expect(screen.querySelector(".session__views")).toBeNull();
    screen.querySelector<HTMLButtonElement>(".icon-tap")?.click();
    expect(back).toHaveBeenCalled();
  });
});
