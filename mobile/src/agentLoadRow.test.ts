import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { createAgentLoadRow } from "./agentLoadRow";
import { chooseLoad, finishLoad, loadDisplay, receiveLoad, type LoadState } from "./agentLoadState";
import { terminalReceipts } from "./handoverMessages";
import type { AgentLoad } from "./agentLoadWire";
import { invoke } from "./invokeCommand";

vi.mock("./invokeCommand", () => ({ invoke: vi.fn() }));

const offer = { line: { episode: "long", held_up_seconds: 5400 }, can_handover: true, can_compact: true };
const target = { boxId: "box", agentId: "agent" };
const status = (state: NonNullable<AgentLoad["handover"]>["state"], reason?: string): AgentLoad =>
  ({ ...offer, can_handover: false, can_compact: false, handover: { episode: "job", state, reason } });
const read = (agent_load: AgentLoad, previous: LoadState = {}) =>
  receiveLoad(previous, { agent_load_v1: true, agent_load });

describe("one row above the composer", () => {
  it("retains a lost key only for the same episode and ignores a late answer from the previous chat", () => {
    let id = 0;
    const start = (state: LoadState) => {
      const fresh = (action: "handover" | "compact") => ({ action, action_id: String(++id) });
      return chooseLoad(chooseLoad(state, "ask", fresh), "confirm", fresh);
    };
    const first = start(read(offer));
    expect(start(first)).toBe(first);
    const lost = finishLoad(first, first.sending!, "lost");
    const again = start(receiveLoad(lost, { agent_load_v1: true }));
    expect(again.sending?.request).toBe(first.sending?.request);
    const accepted = finishLoad(again, again.sending!, "accepted");
    expect(start(accepted).sending?.request).not.toEqual(first.sending?.request);
    const other = start(read({ ...offer, line: { ...offer.line, episode: "other" } }, lost));
    expect(other.sending?.request).not.toEqual(first.sending?.request);
    expect(finishLoad(other, first.sending!, "refused")).toBe(other);
    expect(receiveLoad(lost, { agent_load_v1: false }).load).toBeUndefined();
  });

  it("settles the hub's separately titled messages once per user entry", () => {
    const held = terminalReceipts();
    for (const text of ["First", "Second", "First"]) held.add(text);
    const person = (text: string) => ({ role: "user" as const, text });
    const first = person("Message from the person\n\nFirst");
    const second = person("Message from the person\n\nSecond");
    const page = { conversationId: "new", historyComplete: true, entries: [
      person("I saw Message from the person\n\nFirst"), person("Message from the person\nSecond"),
      person("Message from the person\n\nSecond part"), { ...first, role: "agent" as const },
    ] };
    held.read(page);
    expect(held.texts()).toEqual(["First", "Second", "First"]);
    page.entries.push(first, second);
    held.read(page);
    held.read(page);
    expect(held.texts()).toEqual(["First"]);
    page.entries.push(first);
    held.read(page);
    expect(held.texts()).toEqual([]);
  });

  it("settles a titled message whose spacing the terminal changed", () => {
    const held = terminalReceipts();
    held.add("Run\tthe tests\n\nthen stop");
    held.read({ conversationId: "new", historyComplete: true, entries: [
      { role: "user", text: "Message from the person\n\nRun the tests\nthen stop\n" },
    ] });
    expect(held.texts()).toEqual([]);
  });

  it("settles identical held messages one at a time in the replacement terminal", () => {
    const held = terminalReceipts();
    held.add("continue");
    held.add("continue");
    const item = { role: "user" as const, text: "continue" };
    const page = { conversationId: "new", historyComplete: true, entries: [item] };
    held.read(page);
    held.read(page);
    expect(held.texts()).toEqual(["continue"]);
    held.read({ ...page, entries: [item, item] });
    expect(held.texts()).toEqual([]);
  });

  it("only offers an action on a long line and steps aside for pending input or the keyboard", () => {
    expect(loadDisplay(read({ ...offer, line: undefined }), false, false)).toBeUndefined();
    expect(loadDisplay(read({ ...offer, can_handover: false, can_compact: false }), false, false)).toBeUndefined();
    for (const [pending, keyboard] of [[true, false], [false, true]]) {
      expect(loadDisplay(read(offer), pending, keyboard)).toBeUndefined();
      for (const phase of ["waiting", "writing", "starting", "compacting", "failed", "uncertain"] as const) {
        expect(loadDisplay(read(status(phase)), pending, keyboard)?.kind).toBe(phase);
      }
    }
  });

  it("wraps the label in the space left by a 44 px close target at 320 px", () => {
    const css = readFileSync(join(__dirname, "agentLoadRow.css"), "utf8");
    expect(css).toContain("minmax(0, 1fr) 44px");
    expect(css).toContain("min-height: 44px");
    expect(css).toContain("max-width: 100%");
    expect(css).toContain("overflow-wrap: anywhere");
    expect(css).toContain("white-space: normal");
  });

  const make = (value: AgentLoad, terminal = false) => {
    const row = createAgentLoadRow({ load: { hubId: "hub", target } }, terminal, () => {});
    onTestFinished(row.hide);
    document.body.append(row.node);
    row.read({ agent_load_v1: true, agent_load: value });
    return row;
  };
  it.each([[1, "1 worker"], [3, "3 workers"]] as const)("shows %i workers on the phone", (workers, words) => {
    const row = make({ can_handover: false, can_compact: false,
      hand_off: { name: "Sam", work: "Review the tests", workers } });
    expect(row.node.textContent).toContain(`Handed to Sam with ${words}: Review the tests`);
  });
  const hand_off = { name: "Sam", work: "Review the tests", workers: 3 };
  const lines = (node: Element) => [...node.querySelectorAll("p")].map((each) => each.textContent);
  it("keeps the handed work in a paragraph of its own, at most three lines long", () => {
    const row = make({ ...offer, hand_off });
    expect(lines(row.node)).toEqual([
      "Handed to Sam with 3 workers: Review the tests", expect.stringMatching(/^This agent /),
    ]);
    const css = readFileSync(join(__dirname, "agentLoadRow.css"), "utf8");
    expect(css).toMatch(/\.agent-load-handed \{[^}]*-webkit-line-clamp: 3;/);
  });
  it.each([
    ["alone", { can_handover: false, can_compact: false, hand_off }],
    ["with an offer", { ...offer, hand_off }],
  ] as const)("hides the handed work %s while the person types or a request is open", async (_, load) => {
    onTestFinished(() => { delete document.documentElement.dataset.keyboard; });
    const row = make(load);
    const shown = lines(row.node);
    document.documentElement.dataset.keyboard = "on";
    await flush();
    expect(row.node.hidden).toBe(true);
    expect(lines(row.node)).toEqual([]);
    delete document.documentElement.dataset.keyboard;
    await flush();
    expect(row.node.hidden).toBe(false);
    expect(lines(row.node)).toEqual(shown);
    row.blocked(true);
    expect(row.node.hidden).toBe(true);
    row.blocked(false);
    expect(row.node.hidden).toBe(false);
    expect(lines(row.node)).toEqual(shown);
  });
  it("leaves the handover's own progress in place while the handed work steps aside", () => {
    const row = make({ ...status("writing"), hand_off });
    const progress = lines(row.node)[1];
    row.blocked(true);
    expect(lines(row.node)).toEqual([progress]);
    row.blocked(false);
    expect(lines(row.node)).toEqual(["Handed to Sam with 3 workers: Review the tests", progress]);
  });
  const buttons = () => [...document.querySelectorAll("button")];
  const tap = (name: string) => {
    const button = buttons().find((each) => each.textContent === name || each.getAttribute("aria-label") === name);
    if (!button) throw new Error(`Missing ${name}`);
    button.click();
    return button;
  };
  const request = () => vi.mocked(invoke).mock.lastCall?.[1] as { input: { request: { action_id: string } } };
  const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

  it.each(["Start fresh with a handover", "Start fresh"])("keeps a press on %s across a new duration", async (label) => {
    const row = make(offer);
    const confirming = label === "Start fresh";
    if (confirming) tap("Start fresh with a handover");
    const sheet = document.querySelector(".agent-load-sheet");
    const line = row.node.querySelector("p");
    const button = buttons().find((entry) => entry.textContent === label)!;
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "accepted" });
    button.focus();
    button.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    row.read({ agent_load_v1: true, agent_load: offer });
    row.read({ agent_load_v1: true, agent_load: { ...offer, line: { ...offer.line, held_up_seconds: 5520 } } });
    expect(row.node.querySelector("p")).toBe(line);
    expect(row.node.textContent?.replaceAll("\u00a0", " ")).toContain("1 h 32 min");
    expect(button.isConnected).toBe(true);
    expect(document.activeElement).toBe(button);
    expect(document.querySelector(".agent-load-sheet")).toBe(sheet);
    button.dispatchEvent(new Event("pointerup", { bubbles: true }));
    button.click();
    await flush();
    if (confirming) {
      expect(invoke).toHaveBeenCalledTimes(1);
      expect(request().input.request).toMatchObject({ action: "handover" });
    } else {
      expect(document.querySelectorAll(".agent-load-sheet")).toHaveLength(1);
      expect(invoke).not.toHaveBeenCalled();
    }
  });

  it("animates a sheet on entry only and keeps focus on a repeated notice", () => {
    const row = make(offer);
    tap("Start fresh with a handover");
    const sheet = document.querySelector(".agent-load-sheet")!;
    expect(sheet.classList.contains("motion-enter")).toBe(true);
    expect(document.activeElement).toBe(sheet.querySelector(".sheet__panel"));
    sheet.dispatchEvent(new Event("animationend"));
    row.read({ agent_load_v1: true, agent_load: offer });
    expect(document.querySelector(".agent-load-sheet")).toBe(sheet);
    expect(sheet.classList.contains("motion-enter")).toBe(false);
    tap("Keep this conversation");
    tap("Start fresh with a handover");
    expect(document.querySelector(".agent-load-sheet.motion-enter")).not.toBeNull();
  });

  it("keeps large text scrollable and removes only the sheet panel outline", () => {
    const css = readFileSync(join(__dirname, "agentLoadRow.css"), "utf8");
    expect(css).toMatch(/\.agent-load\s*\{[^}]*max-height: calc\(var\(--app-viewport-height, 100dvh\) \* 0\.45\)/);
    expect(css).toMatch(/\.agent-load\s*\{[^}]*overflow-y: auto/);
    expect(css).toMatch(/\.agent-load\s*\{[^}]*grid-auto-rows: max-content/);
    expect(css).toMatch(/\.agent-load-sheet \.sheet__panel > \*\s*\{[^}]*flex: none/);
    expect(css).toMatch(/\.agent-load-sheet \.sheet__panel\s*\{[^}]*outline: none/);
  });

  it("names compaction in the waiting line and cancels only that episode", async () => {
    const row = make({ ...offer, handover: { state: "waiting", episode: "summary", compact: true } });
    expect(row.node.querySelector("p")?.textContent).toBe("Compacting starts when the agent finishes its current turn.");
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "accepted" });
    tap("Cancel");
    await flush();
    expect(request().input.request).toEqual({ action: "cancel", episode: "summary" });
  });

  it("introduces the compaction failure reason without assuming it is a clause", () => {
    const row = make({ ...offer, handover: { state: "failed", episode: "summary", compact: true, reason: "empty" } });
    expect(row.node.querySelector("p")?.textContent).toBe("The conversation couldn't be compacted: no answer.");
  });

  it("responds to keyboard changes without waiting for another watch reading", async () => {
    const row = make(offer);
    document.documentElement.dataset.keyboard = "on";
    await flush();
    expect(row.node.hidden).toBe(true);
    document.documentElement.removeAttribute("data-keyboard");
    await flush();
    expect(row.node.hidden).toBe(false);
    row.read({ agent_load_v1: true, agent_load: status("writing") });
    document.documentElement.dataset.keyboard = "on";
    await flush();
    expect(row.node.hidden).toBe(false);
  });
  afterEach(() => {
    document.body.replaceChildren();
    vi.resetAllMocks();
    document.documentElement.removeAttribute("data-keyboard");
  });

  it("names the terminal only where a terminal exists and does not offer cancel while writing", () => {
    const chat = make(status("starting"));
    expect(chat.node.textContent).toBe("The new conversation is starting.");
    const terminal = make(status("starting"), true);
    expect(terminal.node.textContent).toContain("If it asks a question in its terminal, answer it there.");
    terminal.read({ agent_load_v1: true, agent_load: status("writing") });
    expect(terminal.node.textContent).toBe("Writing a handover…");
    expect(buttons()).toHaveLength(0);
  });

  it("does not take a tap on a stale sheet or after leaving", async () => {
    const row = make(offer);
    tap("Start fresh with a handover");
    const old = buttons().find((b) => b.textContent === "Start fresh")!;
    row.read({ agent_load_v1: true, agent_load: status("waiting") });
    old.click();
    expect(invoke).not.toHaveBeenCalled();
    expect(buttons().map((button) => button.textContent)).toEqual(["Cancel handover"]);
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "refused" });
    tap("Cancel handover");
    row.hide();
    await flush();
    expect(row.node.hidden).toBe(true);
    expect(row.node.textContent).toBe("");
  });

  it.each([
    [offer, "Hide", "dismiss", "long"],
    [status("waiting"), "Cancel handover", "cancel", "job"],
    [status("failed", "question"), "Hide", "dismiss", "job"],
    [status("uncertain"), "Send it again", "resend", "job"],
    [status("uncertain"), "Hide", "dismiss", "job"],
  ] as const)("sends the episode visible at the press of %s %s", async (value, label, action, episode) => {
    const row = make(value);
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "stale" });
    const pressed = tap(label);
    pressed.click();
    expect(buttons().every((button) => button.disabled)).toBe(true);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("hub_agent_context", {
      id: "hub", input: { ...target, request: { action, episode } },
    });
    await flush();
    expect(row.node.textContent).toContain("changed");
    expect(buttons().every((button) => !button.disabled)).toBe(true);
  });

  it.each(["handover", "compact"] as const)("asks before %s and keeps only an unanswered press", async (action) => {
    const row = make(offer);
    const confirm = () => {
      tap("Start fresh with a handover");
      expect(document.querySelector(".sheet__title")?.textContent).toBe("Start a fresh conversation?");
      if (action === "compact") {
        tap("Compact with a short summary");
        expect(document.querySelector(".sheet__note")?.textContent).toContain("leaves out");
      }
      tap(action === "compact" ? "Compact" : "Start fresh").click();
    };
    vi.mocked(invoke).mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce({ outcome: "unknown" })
      .mockResolvedValueOnce({ outcome: "busy" }).mockResolvedValueOnce({ outcome: "refused" });
    confirm();
    expect(invoke).toHaveBeenCalledTimes(1);
    const first = request().input.request;
    expect(first).toEqual({ action, action_id: expect.stringMatching(/^press-/) });
    await flush();
    expect(row.node.textContent).toContain("connection");
    confirm();
    expect(request().input.request).toEqual(first);
    await flush();
    expect(row.node.textContent).toContain("confirm");
    confirm();
    expect(request().input.request).toEqual(first);
    await flush();
    expect(row.node.textContent).toContain("busy");
    confirm();
    expect(request().input.request.action_id).not.toBe(first.action_id);
    await flush();
    expect(row.node.textContent).toContain("declined");
  });

  it("asks again before retrying compaction, even if the same reading arrives", async () => {
    const job = { ...offer, can_compact: false, handover: { state: "failed", compact: true, episode: "summary" } } as const;
    const row = make(job);
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "accepted" });
    tap("Try again");
    expect(invoke).not.toHaveBeenCalled();
    row.read({ agent_load_v1: true, agent_load: job });
    tap("Compact");
    await flush();
    expect(request().input.request).toEqual({ action: "compact", action_id: expect.any(String) });
  });

  it("offers just the supported choice, allows backing out and retries the failed operation", async () => {
    const row = make({ ...offer, can_compact: false });
    tap("Start fresh with a handover");
    expect(document.querySelector(".sheet")?.textContent).not.toContain("Compact");
    tap("Keep this conversation");
    row.read({ agent_load_v1: true, agent_load: { ...offer, can_handover: false } });
    tap("Compact with a short summary");
    tap("Don't compact");
    expect(invoke).not.toHaveBeenCalled();
    row.read({ agent_load_v1: true, agent_load: status("failed", "interleaved") });
    expect(row.node.textContent).toContain("another message came in between");
    vi.mocked(invoke).mockResolvedValueOnce({ outcome: "accepted" });
    tap("Try again");
    await flush();
    expect(request().input.request).toEqual({ action: "handover", action_id: expect.any(String) });
  });
});
