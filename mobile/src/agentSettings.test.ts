import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import { beforeEach, describe, expect, it } from "vitest";
import {
  agentSettingActions,
  agentSettingMenuItem,
  agentSettingRefusalText,
  agentSettingShown,
} from "./agentSettings";
import { type HubSessions, routesForRow } from "./allSessions";
import type { HubProbeSession } from "./ipc";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

beforeEach(() => {
  localStorage.clear();
  saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
});

function row(sessionId: string, presentation?: SessionPresentation): HubProbeSession {
  return {
    session_id: sessionId,
    session_name: null,
    workspace_id: "workspace_1",
    session_class: "standalone",
    lifecycle: "ready",
    provider_id: "claude-code",
    runner_principal: "user",
    runner_instance: "i",
    channel_epoch: "e",
    host_instance_id: "h",
    terminal_epoch: "t",
    capabilities: [],
    ready: true,
    launch_program: null,
    box_id: "this-laptop",
    box_label: "Laptop",
    presentation,
  };
}

function hub(hubId: string, sessions: HubProbeSession[], reachable = true): HubSessions {
  return { hubId, hubLabel: hubId, reachable, sessions };
}

function actionsFor(hubs: HubSessions[], key: string) {
  return agentSettingActions(routesForRow({ census: [], hubs }, key));
}

const offered = { agentId: "agent-1", agentSettings: ["notifications_muted"] } as const;

describe("agentSettingActions", () => {
  it("offers a mute for an agent the computer lets this phone mute", () => {
    const [action] = actionsFor([hub("hub-a", [row("s-1", offered)])], "s-1");

    expect(action).toMatchObject({
      id: "setting-notifications_muted",
      hubId: "hub-a",
      agentId: "agent-1",
      label: "Mute notifications",
      setting: { kind: "notifications_muted", muted: true },
      done: "Notifications muted",
    });
  });

  it("offers the unmute for a muted agent", () => {
    const [action] = actionsFor(
      [hub("hub-a", [row("s-1", { ...offered, notificationsMuted: true })])],
      "s-1",
    );

    expect(action).toMatchObject({
      label: "Unmute notifications",
      setting: { kind: "notifications_muted", muted: false },
      done: "Notifications unmuted",
    });
  });

  it("offers nothing where the computer offers nothing", () => {
    const hubs = [
      hub("older", [row("s-older", { agentId: "agent-1", notificationsMuted: true })]),
      hub("shell", [row("s-shell", { kind: "term" })]),
      hub("later", [row("s-later", { agentId: "agent-2", agentSettings: ["a_later_kind"] })]),
      hub("away", [row("s-away", offered)], false),
    ];

    for (const sessionId of ["s-older", "s-shell", "s-later", "s-away", "s-missing"]) {
      expect(actionsFor(hubs, sessionId), sessionId).toEqual([]);
    }
  });

  /** #1329: the desktop account menu's switch, where the computer knows the
   * agent's pin; it sits above the mute, next to Switch account. */
  it("offers the switch that keeps an agent on its account, showing its pin", () => {
    const pinnable = { agentId: "agent-1", agentSettings: ["notifications_muted", "recovery_pinned"] };
    const [off, mute] = actionsFor([hub("hub-a", [row("s-1", pinnable)])], "s-1");
    expect(off).toMatchObject({
      id: "setting-recovery_pinned",
      label: "Keep on this account",
      checked: false,
      setting: { kind: "recovery_pinned", pinned: true },
      done: "Kept on this account",
    });
    expect(mute).not.toHaveProperty("checked");
    // The menu draws the switch with its state; an action stays an action.
    const run = () => {};
    expect(agentSettingMenuItem(off, run)).toEqual({
      id: "setting-recovery_pinned",
      label: "Keep on this account",
      icon: off.icon,
      checked: false,
      run,
    });
    expect(agentSettingMenuItem(mute, run)).not.toHaveProperty("checked");

    const [on] = actionsFor(
      [hub("hub-a", [row("s-1", { ...pinnable, recoveryPinned: true })])],
      "s-1",
    );
    expect(on).toMatchObject({
      label: "Keep on this account",
      checked: true,
      setting: { kind: "recovery_pinned", pinned: false },
      done: "No longer kept on this account",
    });
  });

  it("offers the switch that follows an agent's pull request, showing its state", () => {
    const followable = {
      agentId: "agent-1",
      agentSettings: ["notifications_muted", "follow_pull_request", "recovery_pinned"],
    };
    const [pin, followOff, mute] = actionsFor([hub("hub-a", [row("s-1", followable)])], "s-1");
    expect(pin.id).toBe("setting-recovery_pinned");
    expect(mute.id).toBe("setting-notifications_muted");
    expect(followOff).toMatchObject({
      id: "setting-follow_pull_request",
      label: "Follow its pull request",
      checked: false,
      setting: { kind: "follow_pull_request", following: true },
      done: "Dure will tell the agent when a check fails or a review arrives on its pull request.",
    });
    const run = () => {};
    expect(agentSettingMenuItem(followOff, run)).toEqual({
      id: "setting-follow_pull_request",
      label: "Follow its pull request",
      icon: followOff.icon,
      checked: false,
      run,
    });

    const [, followOn] = actionsFor(
      [hub("hub-a", [row("s-1", { ...followable, followPullRequest: true })])],
      "s-1",
    );
    expect(followOn).toMatchObject({
      label: "Follow its pull request",
      checked: true,
      setting: { kind: "follow_pull_request", following: false },
      done: "No longer following its pull request",
    });
  });

  it("combines settings offered by different reachable routes for the same row", () => {
    const laptop = hub("hub-laptop", [
      row("s-1", { agentId: "agent-1", agentSettings: ["recovery_pinned", "notifications_muted"] }),
    ]);
    const host = hub("hub-host", [
      row("s-1", {
        agentId: "agent-1",
        agentSettings: ["follow_pull_request", "notifications_muted"],
        followPullRequest: true,
      }),
    ]);

    expect(actionsFor([laptop, host], "s-1")).toMatchObject([
      { id: "setting-recovery_pinned", hubId: "hub-laptop", checked: false },
      { id: "setting-follow_pull_request", hubId: "hub-host", checked: true },
      { id: "setting-notifications_muted", hubId: "hub-laptop" },
    ]);
  });

  it("asks the reachable computer that names the agent", () => {
    const hubs = [hub("away", [row("s-1", offered)], false), hub("here", [row("s-1", offered)])];

    expect(actionsFor(hubs, "s-1").map((action) => action.hubId)).toEqual(["here"]);
  });
});

describe("agentSettingShown", () => {
  const [mute] = actionsFor([hub("hub-a", [row("s-1", offered)])], "s-1");

  it("waits until the computer's row carries the value it applied", () => {
    expect(agentSettingShown([hub("hub-a", [row("s-1", offered)])], mute)).toBe(false);
    expect(agentSettingShown([hub("hub-a", [row("s-1", { ...offered, notificationsMuted: true })])], mute))
      .toBe(true);
  });

  it("waits for a pin as for a mute", () => {
    const pinnable = { agentId: "agent-1", agentSettings: ["recovery_pinned"] };
    const [keep] = actionsFor([hub("hub-a", [row("s-1", pinnable)])], "s-1");
    expect(agentSettingShown([hub("hub-a", [row("s-1", pinnable)])], keep)).toBe(false);
    expect(
      agentSettingShown([hub("hub-a", [row("s-1", { ...pinnable, recoveryPinned: true })])], keep),
    ).toBe(true);
  });

  it("waits for pull request following as for other settings", () => {
    const followable = { agentId: "agent-1", agentSettings: ["follow_pull_request"] };
    const [follow] = actionsFor([hub("hub-a", [row("s-1", followable)])], "s-1");
    expect(agentSettingShown([hub("hub-a", [row("s-1", followable)])], follow)).toBe(false);
    expect(
      agentSettingShown([hub("hub-a", [row("s-1", { ...followable, followPullRequest: true })])], follow),
    ).toBe(true);
  });

  it("reads only the computer that applied it, and stops waiting for a row that is gone", () => {
    const elsewhere = hub("hub-b", [row("s-1", { ...offered, notificationsMuted: true })]);

    expect(agentSettingShown([elsewhere, hub("hub-a", [row("s-1", offered)])], mute)).toBe(false);
    expect(agentSettingShown([hub("hub-a", [])], mute)).toBe(true);
  });
});

describe("agentSettingRefusalText", () => {
  it("names what the person can do, and falls back for a reason it cannot act on", () => {
    expect(agentSettingRefusalText("screen_unreachable")).toBe(
      "Dure is not open on the computer. Open it and try again.",
    );
    expect(agentSettingRefusalText("agent_unknown")).toBe("The computer no longer has this agent.");
    expect(agentSettingRefusalText("apply_failed")).toBe(
      "The computer could not change the setting. Try again.",
    );
    expect(agentSettingRefusalText("no_branch")).toBe(
      "This agent has no branch of its own to follow.",
    );
    for (const code of ["unknown", "invalid_request", null] as const) {
      expect(agentSettingRefusalText(code), String(code)).toBe("The computer did not change the setting.");
    }
  });
});
