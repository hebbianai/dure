import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { describe, expect, it } from "vitest";
import { DELIVERY_UNCONFIRMED_WORDS } from "@/lib/agents/chat/unconfirmedDelivery";
import {
  actionError,
  actionNotice,
  agentChatActive,
  agentChatProviderExited,
  agentChatResponding,
  applyTimelineAnswer,
  choose,
  deletedMessages,
  finalAnswer,
  lastTurnFailure,
  mergeNewest,
  mergeOlder,
  phoneResends,
  pollDelay,
  questionAnswers,
  shownItems,
  timelineFailure,
  turnFailures,
} from "./agentChat";
import type { AgentChatQuestion } from "./agentChatPendingWire";
import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { en } from "./locales/en";
import { ko } from "./locales/ko";

function message(sequence: number, text = `message ${sequence}`): AgentChatItem {
  return { kind: "message", sequence, role: "agent", text };
}

function timeline(items: AgentChatItem[], older: number | null = null): AgentChatTimeline {
  return {
    provider_id: "claude",
    items,
    older,
    history_complete: true,
    latest: 99,
    turn: null,
    live_text: null,
    pending: [],
    queued: [],
  };
}

const commandError = (code: string) => ({ code, message: code });

const sequences = (items: readonly AgentChatItem[]) =>
  items.map((item) => (item.kind === "unknown" ? undefined : item.sequence));

describe("the last turn's answer", () => {
  const person = (sequence: number): AgentChatItem => ({ kind: "message", sequence, role: "user", text: "Fix it" });
  const tool = (sequence: number): AgentChatItem => ({ kind: "tool", sequence, name: "Bash", state: "completed" });
  const ended = (sequence: number, state: "turn_failed" | "turn_canceled" | "session_exited"): AgentChatItem => ({
    kind: "status",
    sequence,
    state,
  });

  it("is the agent's last message since the turn began", () => {
    const items = [person(1), message(2, "Looking."), tool(3), message(4, "Fixed.")];
    expect(finalAnswer(timeline(items))).toBe("Fixed.");
    // What follows the answer without ending a turn of its own hides nothing:
    // a compaction, the program's exit, a row a later computer sends.
    expect(
      finalAnswer(
        timeline([...items, { kind: "conversation_summary", sequence: 5 }, ended(6, "session_exited"), { kind: "unknown" }]),
      ),
    ).toBe("Fixed.");
    // A page that starts inside the turn still holds its answer.
    expect(finalAnswer(timeline([tool(3), message(4, "Fixed.")], 3))).toBe("Fixed.");
  });

  it("is never an earlier turn's, nor a stopped or running one's", () => {
    const first = [person(1), message(2, "First answer")];
    expect(finalAnswer(timeline([...first, person(3), tool(4)]))).toBeUndefined();
    expect(finalAnswer(timeline([...first, person(3), message(4, "Half"), ended(5, "turn_failed")]))).toBeUndefined();
    expect(finalAnswer(timeline([...first, person(3), message(4, "Half"), ended(5, "turn_canceled")]))).toBeUndefined();
    expect(finalAnswer({ ...timeline(first), turn: { turn_id: "turn-2" } })).toBeUndefined();
    expect(finalAnswer(timeline([]))).toBeUndefined();
  });

  it("is never the answer before a turn that a deleted message opened (#5097)", () => {
    // Its computer sends the message without its words, and where the delete
    // happened a row that names it.
    const gone: AgentChatItem = { kind: "message", sequence: 3, role: "user", text: "", client_message_id: "m-3" };
    const deleted: AgentChatItem = { kind: "message_deleted", sequence: 5, client_message_id: "m-3" };
    const first = [person(1), message(2, "First answer")];
    expect(finalAnswer(timeline([...first, gone, tool(4), deleted]))).toBeUndefined();
    // The row that says so hides no answer.
    expect(finalAnswer(timeline([...first, { ...deleted, client_message_id: "m-1" }]))).toBe("First answer");
  });
});

describe("a message its sender deleted (#5097)", () => {
  const person = (sequence: number, id: string, text = "Fix it"): AgentChatItem => ({
    kind: "message",
    sequence,
    role: "user",
    text,
    client_message_id: id,
  });
  const deleted = (sequence: number, id: string): AgentChatItem => ({ kind: "message_deleted", sequence, client_message_id: id });

  it("is named by the rows that say so, on every page the chat holds", () => {
    const older = timeline([person(1, "m-1"), message(2)], null);
    const newest = timeline([message(8), deleted(9, "m-1")], 8);
    const held = mergeNewest(older, newest);
    expect(sequences(held.items)).toEqual([1, 2, 8, 9]);
    expect([...deletedMessages(held.items)]).toEqual(["m-1"]);
    expect(deletedMessages(older.items).size).toBe(0);
  });

  it("leaves an agent that exited reading so when a message is deleted afterwards", () => {
    const exited: AgentChatItem = { kind: "status", sequence: 8, state: "session_exited" };
    const at = (items: AgentChatItem[], latest: number): AgentChatTimeline => ({ ...timeline(items), latest });
    expect(agentChatProviderExited(at([message(7), exited], 8))).toBe(true);
    expect(agentChatProviderExited(at([message(7), exited, deleted(9, "m-1")], 9))).toBe(true);
    // Not behind another row, and not where the page's end is not the conversation's.
    expect(agentChatProviderExited(at([exited, deleted(9, "m-1"), message(10)], 10))).toBe(false);
    expect(agentChatProviderExited(at([exited, deleted(9, "m-1")], 10))).toBe(false);
    expect(agentChatProviderExited(at([exited], 9))).toBe(false);
  });

  it("is no row of its own, and takes with it the row that said its delivery could not be confirmed", () => {
    const unconfirmed = (id: string): AgentChatItem => ({
      kind: "error",
      sequence: 4,
      code: "agent_conversation_turn_unconfirmed",
      message: "Message delivery could not be confirmed. Check the conversation before sending again.",
      client_message_id: id,
    });
    // The message is on an earlier page, so that row would stand alone.
    expect(sequences(shownItems([unconfirmed("m-1"), message(5), deleted(6, "m-1")]))).toEqual([5]);
    expect(sequences(shownItems([unconfirmed("m-2"), message(5), deleted(6, "m-1")]))).toEqual([4, 5]);
  });
});

describe("agent chat timeline", () => {
  it("shows a timeline and says when it changed", () => {
    const first = applyTimelineAnswer(undefined, { outcome: "timeline", timeline: timeline([message(1)]) });
    expect(first).toMatchObject({ kind: "show", changed: true });
    if (first.kind !== "show") throw new Error("shown");
    const same = applyTimelineAnswer(first.timeline, { outcome: "timeline", timeline: timeline([message(1)]) });
    expect(same).toMatchObject({ kind: "show", changed: false });
  });

  it("keeps the older rows the person paged back to when a poll reads the newest page", () => {
    const paged = mergeOlder(timeline([message(5), message(6)], 5), timeline([message(3), message(4)], 3));
    expect(paged.items.map((item) => (item.kind === "message" ? item.sequence : 0))).toEqual([3, 4, 5, 6]);
    expect(paged.older).toBe(3);
    const polled = mergeNewest(paged, timeline([message(5), message(6), message(7)], 5));
    expect(polled.items.map((item) => (item.kind === "message" ? item.sequence : 0))).toEqual([3, 4, 5, 6, 7]);
    expect(polled.older).toBe(3);
  });

  it("says a message is held only while the newest page says so", () => {
    const held = (sequence: number): AgentChatItem => ({ kind: "message", sequence, role: "user", text: "lint", held: true });
    const first = timeline([held(4), message(5)], 4);
    // Still on the newest page: it says what the agent holds.
    expect(mergeNewest(first, timeline([held(4), message(5), message(6)], 4)).items[0]).toEqual(held(4));
    // Kept from an earlier answer: it may have been taken up since.
    const polled = mergeNewest(first, timeline([message(5), message(6)], 5));
    expect(polled.items[0]).toEqual({ ...held(4), held: false });
  });

  it("takes the newest page as is when it holds the whole conversation", () => {
    const paged = timeline([message(1), message(2)], 1);
    const whole = timeline([message(1), message(2), message(3)]);
    expect(mergeNewest(paged, whole)).toEqual(whole);
  });

  it("keeps the computer's own word on whether the history has a gap, whatever pages are loaded", () => {
    for (const complete of [true, false]) {
      const newest = { ...timeline([message(5), message(6)], 5), history_complete: complete };
      const older = { ...timeline([message(3)], 3), history_complete: !complete };
      const paged = mergeOlder(newest, older);
      expect(paged).toMatchObject({ older: 3, history_complete: complete });
      expect(mergeOlder(newest, { ...older, older: null })).toMatchObject({ older: null, history_complete: complete });
      const moved = { ...timeline([message(6), message(7)], 6), history_complete: !complete };
      expect(mergeNewest(paged, moved)).toMatchObject({ older: 3, history_complete: !complete });
    }
  });

  it("still offers Send again once a new row or an older page comes in", () => {
    const lost: AgentChatItem[] = [
      { kind: "message", sequence: 5, role: "user", text: "Also run lint", client_message_id: "steered" },
      { kind: "error", sequence: 6, client_message_id: "steered", code: "agent_conversation_turn_unconfirmed", message: DELIVERY_UNCONFIRMED_WORDS },
    ];
    const offered = (shown: AgentChatTimeline) => [...phoneResends(shown, new Map()).keys()];
    const first = timeline(lost, 5);
    expect(offered(first)).toEqual(["steered"]);
    expect(offered(mergeNewest(first, timeline([lost[1]!, message(7)], 6)))).toEqual(["steered"]);
    expect(offered(mergeOlder(first, timeline([message(3)], 3)))).toEqual(["steered"]);
  });

  it("waits on a refusal rather than giving up", () => {
    expect(applyTimelineAnswer(undefined, { outcome: "refused", code: "agent_not_found" })).toEqual({
      kind: "wait",
      wait: "agent_not_found",
    });
    expect(applyTimelineAnswer(undefined, { outcome: "refused", code: "quota" as never })).toEqual({
      kind: "wait",
      wait: "unknown",
    });
  });

  /** Acceptance: an older computer reads as "update the desktop", not an error. */
  it("asks to update the computer after repeated silent closes or an older chat version", () => {
    let run = 0;
    const steps = [1, 2, 3].map(() => {
      const failed = timelineFailure(commandError("conversation_no_answer"), run);
      run = failed.silentCloses;
      return failed.step;
    });
    expect(steps.slice(0, 2)).toEqual([
      { kind: "wait", wait: "unreachable" },
      { kind: "wait", wait: "unreachable" },
    ]);
    expect(steps[2]).toEqual({ kind: "fallback", fallback: "update_desktop" });
    expect(timelineFailure(commandError("agent_chat_desktop_outdated"), 0).step).toEqual({
      kind: "fallback",
      fallback: "update_desktop",
    });
    expect(timelineFailure(commandError("conversation_version_unsupported"), 0).step).toEqual({
      kind: "fallback",
      fallback: "update_phone",
    });
    expect(timelineFailure(commandError("hub_unreachable"), 2)).toEqual({
      silentCloses: 0,
      step: { kind: "wait", wait: "unreachable" },
    });
  });

  it("polls faster while a turn runs or a request waits", () => {
    expect(agentChatActive(undefined)).toBe(false);
    expect(agentChatActive(timeline([]))).toBe(false);
    expect(agentChatActive({ ...timeline([]), turn: { turn_id: "turn-1" } })).toBe(true);
    expect(agentChatActive({ ...timeline([]), pending: [{ request_id: "r", kind: "unknown" }] })).toBe(true);
  });

  it("responds to a turn only once the agent has taken up its message", () => {
    expect(agentChatResponding(timeline([]))).toBe(false);
    expect(agentChatResponding({ ...timeline([]), turn: { turn_id: "turn-1" } })).toBe(true);
    const held = { ...timeline([]), turn: { turn_id: "turn-1", held: true } };
    expect(agentChatResponding(held)).toBe(false);
    // Still a running turn: the chat keeps asking at the active pace.
    expect(agentChatActive(held)).toBe(true);
  });

  it("asks at the idle pace while the computer tells each change", () => {
    const working = { ...timeline([]), turn: { turn_id: "turn-1" } };
    expect(pollDelay(working, false, 4_000, 12_000)).toBe(4_000);
    expect(pollDelay(working, true, 4_000, 12_000)).toBe(12_000);
    expect(pollDelay(timeline([]), false, 4_000, 12_000)).toBe(12_000);
  });
});

describe("a compaction's summary in the chat", () => {
  const typed = (sequence: number, prompt: string | null, text = "/compact keep the tests"): AgentChatItem => ({
    kind: "message",
    sequence,
    role: "user",
    text,
    client_message_id: prompt,
  });
  const summary = (sequence: number, prompt: string | null, command?: string): AgentChatItem => ({
    kind: "conversation_summary",
    sequence,
    text: "Summary",
    command,
    client_message_id: prompt,
  });
  it("draws a typed /compact as its summary's row, and keeps every other message", () => {
    const items = [
      typed(1, "prompt-a", "Fix the menu"),
      typed(2, "prompt-a"),
      summary(3, "prompt-a", "/compact keep the tests"),
      typed(4, "prompt-b"),
      summary(5, null),
      typed(6, null),
      message(7),
    ];
    expect(sequences(shownItems(items))).toEqual([1, 3, 4, 5, 6, 7]);
  });

  it("finds the message on an older page than its summary", () => {
    const newest = timeline([summary(4, "prompt-a", "/compact")], 3);
    const shown = mergeOlder(newest, timeline([message(1), typed(2, "prompt-a", "/compact")]));
    expect(sequences(shownItems(shown.items))).toEqual([1, 4]);
  });

  it("finds it when a poll brings the summary after the message", () => {
    const before = timeline([message(18), typed(20, "prompt-a", "/compact")], 18);
    const after = mergeNewest(before, timeline([typed(20, "prompt-a", "/compact"), summary(22, "prompt-a", "/compact")], 20));
    expect(sequences(shownItems(after.items))).toEqual([18, 22]);
  });
});

/** A turn of `prompt` from `start`: the person's message, what its provider
 * reported and said, and its failure, as a computer since #2010 sends it. */
function failedTurn(
  prompt: string,
  start: number,
  failure: {
    reason?: string;
    cause?: { error?: string; status?: number; required_runtime_version?: string };
    words?: string;
    text?: string;
  },
): AgentChatItem[] {
  return [
    { kind: "message", sequence: start, role: "user", text: failure.text ?? "Fix the build", client_message_id: prompt },
    ...(failure.cause
      ? [{ kind: "turn_failure_cause" as const, sequence: start + 1, client_message_id: prompt, ...failure.cause }]
      : []),
    ...(failure.words
      ? [{
          kind: "error" as const,
          sequence: start + 2,
          message: failure.words,
          code: "provider_assistant_error",
          client_message_id: prompt,
        }]
      : []),
    { kind: "status", sequence: start + 3, state: "turn_failed", reason: failure.reason, client_message_id: prompt },
  ];
}

/** The newest failure of `items`, as the computer names it, with the
 * message that opened it. */
function failedTimeline(items: AgentChatItem[], overrides: Partial<AgentChatTimeline> = {}): AgentChatTimeline {
  const status = [...items].reverse().find((item) => item.kind === "status");
  return {
    ...timeline(items),
    latest_failure: status ? { sequence: status.sequence, user_input: "Fix the build" } : null,
    ...overrides,
  };
}

describe("a failed turn in the chat", () => {
  const overloaded = "API Error: 529 Overloaded.";
  const tooNew =
    "API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";

  it.each([
    ["usage_limit", undefined, undefined, "agents.chat.turnFailure.usageLimit", null],
    ["usage_limit", { error: "model_quota_exhausted" }, undefined, "agents.chat.turnFailure.thisModelLimit", null],
    ["rate_limit", { error: "rate_limit", status: 429 }, "Rate limited", "agents.chat.turnFailure.rateLimit", "HTTP 429 · Rate limited"],
    ["authentication_failed", { error: "authentication_failed", status: 401 }, "API Error: 401 OAuth token has expired.",
      "agents.chat.turnFailure.authenticationFailed", "API Error: 401 OAuth token has expired."],
    ["context_window_exceeded", undefined, undefined, "agents.chat.turnFailure.contextWindowExceeded", null],
    ["provider_error", { error: "unknown", status: 400, required_runtime_version: "2.1.290" }, tooNew,
      "agents.chat.turnFailure.runtimeOutdated", tooNew],
    ["provider_error", { error: "model_not_found", status: 404 }, "No such model",
      "agents.chat.turnFailure.modelUnavailable", "HTTP 404 · No such model"],
    ["provider_error", { error: "unknown", status: 400 }, "API Error: 400 bad request",
      "agents.chat.turnFailure.requestRejected", "API Error: 400 bad request"],
    ["provider_error", { error: "server_error" }, "Connection dropped", "agents.chat.turnFailure.connectionLost",
      "Connection dropped"],
    ["provider_error", { error: "server_error", status: 529 }, overloaded, "agents.chat.turnFailure.providerUnavailable",
      overloaded],
    ["provider_error", { error: "unknown" }, "socket hang up", "agents.chat.turnFailure.providerError", "socket hang up"],
    ["runtime_replaced", undefined, undefined, "agents.chat.turnFailure.runtimeReplaced", null],
  ] as const)("words %s (%j) with the desktop's sentence and the provider's words beneath it", (reason, cause, words, copy, detail) => {
    const items = failedTurn("prompt-a", 1, { reason, cause, words });
    const failure = turnFailures(failedTimeline(items)).get(4);
    expect(failure).toMatchObject({ copy, detail });
    // A limit takes the phone's limit card, with Switch account.
    expect(failure?.atLimit).toBe(reason === "usage_limit" || reason === "rate_limit" ? true : undefined);
    expect(en[copy]).toBeDefined();
    expect(ko[copy]).toBeDefined();
    // What the provider reported and said is drawn with the failure.
    expect(sequences(shownItems(items))).toEqual([1, 4]);
  });

  it("shows only the skipped hooks that are true now, before the message they came after", () => {
    const hooks = (sequence: number, count: number): AgentChatItem => ({
      kind: "skipped_hooks",
      sequence,
      count,
      hooks: count ? [{ event: "Stop", source: "project", reason: "new" }] : [],
    });
    const said = (sequence: number, role: "user" | "agent"): AgentChatItem => ({
      kind: "message",
      sequence,
      role,
      text: `${sequence}`,
    });
    const first = [said(4, "user"), hooks(5, 1), said(6, "agent"), said(8, "user"), said(9, "agent")];
    expect(sequences(shownItems(first))).toEqual([5, 4, 6, 8, 9]);
    // A later start found more; then everything was approved.
    expect(sequences(shownItems([...first, hooks(12, 2)]))).toEqual([4, 6, 8, 9, 12]);
    expect(sequences(shownItems([...first, hooks(12, 2), hooks(15, 0)]))).toEqual([4, 6, 8, 9]);
    expect(sequences(shownItems([hooks(3, 1)]))).toEqual([3]);
  });

  it("leads with the turn failed, and the error rows right before it beneath, where the computer does not say why", () => {
    const generic = (detail: string | null) => ({ copy: "agentChat.status.turnFailed", detail, recoveries: [] });
    const older: AgentChatItem[] = [
      { kind: "message", sequence: 1, role: "user", text: "Fix the build" },
      { kind: "error", sequence: 2, message: "unknown" },
      { kind: "error", sequence: 3, message: "API Error: 529 Overloaded." },
      { kind: "status", sequence: 4, state: "turn_failed" },
    ];
    expect(turnFailures(timeline(older)).get(4)).toEqual(generic("unknown\nAPI Error: 529 Overloaded."));
    expect(sequences(shownItems(older))).toEqual([1, 4]);
    // An error with other rows after it is not the failure's.
    const apart: AgentChatItem[] = [
      { kind: "error", sequence: 2, message: "unknown" },
      { kind: "tool", sequence: 3, name: "Bash", state: "failed" },
      { kind: "status", sequence: 4, state: "turn_failed" },
    ];
    expect(turnFailures(timeline(apart)).get(4)).toEqual(generic(null));
    expect(sequences(shownItems(apart))).toEqual([2, 3, 4]);
    // A reason this phone does not know yet reads the same, offering nothing.
    const later = failedTurn("prompt-a", 1, { reason: "quota_frozen", cause: { error: "unknown" }, words: "frozen" });
    expect(turnFailures(failedTimeline(later)).get(4)).toEqual(generic("frozen"));
    expect(sequences(shownItems(later))).toEqual([1, 2, 4]);
  });

  it("offers Try again only on the latest failure, while no turn runs, for a cause that may pass", () => {
    const transient = failedTurn("prompt-a", 1, { reason: "provider_error", cause: { error: "server_error", status: 529 },
      words: overloaded });
    const retry = (value: AgentChatTimeline) => turnFailures(value).get(4)?.recoveries;
    expect(retry(failedTimeline(transient))).toEqual([{ kind: "retry", text: "Fix the build" }]);
    // An earlier failure, a running turn, an older computer: nothing to offer.
    expect(retry(failedTimeline(transient, { latest_failure: { sequence: 9 } }))).toEqual([]);
    expect(retry(failedTimeline(transient, { turn: { turn_id: "turn-2" } }))).toEqual([]);
    expect(retry(failedTimeline(transient, { latest_failure: undefined }))).toEqual([]);
    // Signing in needs the computer, but the phone can change accounts.
    const signedOut = failedTurn("prompt-a", 1, { reason: "authentication_failed", cause: { status: 401 } });
    expect(retry(failedTimeline(signedOut))).toEqual([{ kind: "switch_account" }]);
    // The message comes from the computer, whole, or not at all.
    expect(retry(failedTimeline(transient, { latest_failure: { sequence: 4 } }))).toEqual([]);
    expect(retry(failedTimeline(transient, { latest_failure: { sequence: 4, user_input: " " } }))).toEqual([]);
    expect(retry(failedTimeline(transient.slice(1)))).toEqual([{ kind: "retry", text: "Fix the build" }]);
  });

  it("names the failure the conversation ended on, by its row", () => {
    const lost = failedTurn("prompt-a", 1, { reason: "provider_error", cause: { error: "server_error" }, words: "gone" });
    expect(lastTurnFailure(failedTimeline(lost))).toEqual({
      sequence: 4,
      copy: "agents.chat.turnFailure.connectionLost",
      passing: "agents.recovery.fault.connectionLost",
      detail: "gone",
      recoveries: [{ kind: "retry", text: "Fix the build" }],
    });
    // A turn runs since, or none failed.
    expect(lastTurnFailure(failedTimeline(lost, { turn: { turn_id: "turn-2" } }))).toBeUndefined();
    expect(lastTurnFailure(timeline(lost.slice(0, 1)))).toBeUndefined();
    // An older computer names none: the last status says it.
    expect(lastTurnFailure(failedTimeline(lost, { latest_failure: undefined }))).toMatchObject({ sequence: 4, recoveries: [] });
    // There a later message means that turn went well, or nothing failed since.
    expect(lastTurnFailure(failedTimeline([...lost, message(5, "Done.")], { latest_failure: undefined }))).toBeUndefined();
    // A message waits: what holds it stopped the agent, not that turn.
    expect(lastTurnFailure(failedTimeline(lost, { queued: [{ preview: "And now?" }] }))).toBeUndefined();
    // Its row is on a page the phone did not read.
    const outside = failedTimeline([], { latest_failure: { sequence: 9, user_input: "Fix the build" } });
    expect(lastTurnFailure(outside)).toEqual({
      sequence: 9, copy: "agentChat.status.turnFailed", detail: null, recoveries: [],
    });
    expect(lastTurnFailure(outside, presentTurnFailure("authentication_failed"))).toEqual({
      sequence: 9, copy: "agents.chat.turnFailure.authenticationFailed", detail: null, recoveries: [{ kind: "switch_account" }],
    });
  });

  it("draws a cause with its failure across the pages the chat holds", () => {
    const [message, cause, words, failed] = failedTurn("prompt-a", 1, { reason: "provider_error",
      cause: { error: "model_not_found", status: 404 }, words: "No such model" });
    const newest = failedTimeline([failed!], { older: 4 });
    const shown = mergeOlder(newest, timeline([message!, cause!, words!]));
    expect(sequences(shownItems(shown.items))).toEqual([1, 4]);
    expect(turnFailures(shown).get(4)).toMatchObject({
      copy: "agents.chat.turnFailure.modelUnavailable",
      detail: "HTTP 404 · No such model",
    });
  });
});

describe("agent chat actions", () => {
  it("says where a sent message went, only when it did not simply start a turn", () => {
    expect(actionNotice("send", { state: "done", delivery: "started" })).toBeUndefined();
    expect(actionNotice("send", { state: "done", delivery: "steered" })?.key).toBe("agentChat.sent.steered");
    expect(actionNotice("send", { state: "done", delivery: "queued" })?.key).toBe("agentChat.sent.queued");
    expect(actionNotice("send", { state: "done", delivery: "relaunching" })).toEqual({
      key: "agentChat.sent.relaunching", giveBack: false });
    // A delivery this phone does not know yet says nothing rather than something wrong.
    expect(actionNotice("send", { state: "done", delivery: "unknown" })).toBeUndefined();
    expect(actionNotice("interrupt", { state: "done" })).toBeUndefined();
  });

  it("gives a refused or uncertain message back to the composer", () => {
    expect(actionNotice("send", { state: "refused", code: "conversation_changed" })).toEqual({
      key: "chat.returned.identityChanged",
      giveBack: true,
    });
    expect(actionNotice("send", { state: "refused", code: "runtime_unavailable" })).toEqual({
      key: "agentChat.refused.runtimeUnavailable",
      giveBack: true,
    });
    expect(actionNotice("send", { state: "refused", code: "rejected", detail: "usage_limit" })).toEqual({
      key: "agentChat.refused.rejected",
      values: { detail: "usage_limit" },
      giveBack: true,
    });
    expect(actionNotice("send", { state: "unknown" })).toEqual({ key: "agentChat.uncertain", giveBack: true });
    expect(actionNotice("answer", { state: "refused", code: "request_not_found" })).toEqual({
      key: "agentChat.refused.requestNotFound",
      giveBack: false,
    });
    expect(actionError("send")).toEqual({ key: "agentChat.notReached", giveBack: true });
  });

  it("says a refusal's reason in its own words, and the computer's for one it does not know", () => {
    const refused = { state: "refused", code: "rejected", detail: "Answer this on the computer." } as const;
    expect(actionNotice("answer", { ...refused, reason: "answer_on_computer" })).toEqual({
      key: "agentChat.refused.answerOnComputer",
      giveBack: false,
    });
    expect(actionNotice("answer", { ...refused, reason: "phone_not_allowed" })?.key).toBe("answer.phoneNotAllowed");
    expect(actionNotice("answer", { ...refused, reason: "constructor" })?.key).toBe("agentChat.refused.rejected");
    expect(actionNotice("answer", { ...refused, reason: "later" })).toEqual({
      key: "agentChat.refused.rejected",
      values: { detail: "Answer this on the computer." },
      giveBack: false,
    });
  });
});

describe("question cards", () => {
  const questions: AgentChatQuestion[] = [
    {
      id: "db",
      question: "Which database?",
      options: [{ label: "SQLite" }, { label: "Postgres" }],
      multi_select: false,
      allow_other: true,
      is_secret: false,
    },
    {
      id: "checks",
      question: "Which checks?",
      options: [{ label: "lint" }, { label: "test" }, { label: "build" }],
      multi_select: true,
      allow_other: false,
      is_secret: false,
    },
  ];

  it("answers as the desktop card does: own words first, else labels in option order", () => {
    const multi = choose(choose(undefined, 2, true), 0, true);
    expect(questionAnswers(questions, [new Set([1]), multi], ["", ""])).toEqual({
      db: "Postgres",
      checks: "lint, build",
    });
    expect(questionAnswers(questions, [new Set([1]), multi], ["MySQL", ""])).toEqual({
      db: "MySQL",
      checks: "lint, build",
    });
  });

  it("is not ready while a question is unanswered", () => {
    expect(questionAnswers(questions, [new Set([0])], [])).toBeUndefined();
  });

  it("a single choice replaces, a multiple choice toggles", () => {
    expect([...choose(new Set([0]), 1, false)]).toEqual([1]);
    expect([...choose(new Set([0, 1]), 1, true)]).toEqual([0]);
  });
});
