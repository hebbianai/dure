import { describe, expect, it, vi } from "vitest";
import {
  createTerminalBellNotificationHandler,
  shouldDeliverTerminalBellNotification,
} from "@/lib/terminal/terminalBellNotification";

const enabledBell = {
  enabled: true,
  suppressWhenVisible: false,
  terminalBell: true,
  visible: false,
} as const;

describe("terminal bell notification policy", () => {
  it("suppresses generic BEL notifications for provider TUIs", () => {
    expect(
      shouldDeliverTerminalBellNotification({
        ...enabledBell,
        provider: "claude",
      }),
    ).toBe(false);
    expect(
      shouldDeliverTerminalBellNotification({
        ...enabledBell,
        provider: "codex",
      }),
    ).toBe(false);
  });

  it("keeps configured BEL notifications for ordinary shell terminals", () => {
    expect(shouldDeliverTerminalBellNotification(enabledBell)).toBe(true);
    expect(
      shouldDeliverTerminalBellNotification({
        ...enabledBell,
        suppressWhenVisible: true,
        visible: true,
      }),
    ).toBe(false);
    expect(
      shouldDeliverTerminalBellNotification({
        ...enabledBell,
        terminalBell: false,
      }),
    ).toBe(false);
  });

  it("resolves registered providers at delivery time", () => {
    const notify = vi.fn();
    const state = {
      notifyPrefs: enabledBell,
      agents: [{ sessionId: "agent-session", provider: "codex" as const }],
      sessionAgent: {},
      sessionTitle: {},
    };
    const deliver = createTerminalBellNotificationHandler({
      sessionId: "agent-session",
      getState: () => state,
      isVisible: () => false,
      notify,
      translate: (source) => source,
    });

    deliver(1n);

    expect(notify).not.toHaveBeenCalled();
  });

  it("keeps the Agent provider authoritative while rehost joins lag", () => {
    const notify = vi.fn();
    const deliver = createTerminalBellNotificationHandler({
      sessionId: "replacement-session",
      providerHint: "claude",
      getState: () => ({
        notifyPrefs: enabledBell,
        agents: [],
        sessionAgent: {},
        sessionTitle: {},
      }),
      isVisible: () => false,
      notify,
      translate: (source) => source,
    });

    deliver(2n);

    expect(notify).not.toHaveBeenCalled();
  });

  it("delivers ordinary terminal bells with their title and debounces bursts", () => {
    const notify = vi.fn();
    let currentTime = 100;
    const deliver = createTerminalBellNotificationHandler({
      sessionId: "shell-session",
      getState: () => ({
        notifyPrefs: enabledBell,
        agents: [],
        sessionAgent: {},
        sessionTitle: { "shell-session": " Build logs " },
      }),
      isVisible: () => false,
      notify,
      translate: (source) => source,
      now: () => currentTime,
    });

    deliver(3n);
    currentTime += 2999;
    deliver(4n);
    currentTime += 1;
    deliver(5n);

    expect(notify).toHaveBeenCalledTimes(2);
    expect(notify).toHaveBeenLastCalledWith("Build logs", "terminal.bell.rang", {
      eventId: "terminal:shell-session:5",
    });
  });
});
