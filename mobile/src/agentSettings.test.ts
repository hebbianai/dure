import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import { beforeEach, describe, expect, it } from "vitest";
import { agentSettingActions, agentSettingRefusalText, agentSettingShown } from "./agentSettings";
import type { HubSessions } from "./allSessions";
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

const offered = { agentId: "agent-1", agentSettings: ["notifications_muted"] } as const;

describe("agentSettingActions", () => {
  it("offers a mute for an agent the computer lets this phone mute", () => {
    const [action] = agentSettingActions([hub("hub-a", [row("s-1", offered)])], "s-1");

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
    const [action] = agentSettingActions(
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
      expect(agentSettingActions(hubs, sessionId), sessionId).toEqual([]);
    }
  });

  it("asks the reachable computer that names the agent", () => {
    const hubs = [hub("away", [row("s-1", offered)], false), hub("here", [row("s-1", offered)])];

    expect(agentSettingActions(hubs, "s-1").map((action) => action.hubId)).toEqual(["here"]);
  });
});

describe("agentSettingShown", () => {
  const [mute] = agentSettingActions([hub("hub-a", [row("s-1", offered)])], "s-1");

  it("waits until the computer's row carries the value it applied", () => {
    expect(agentSettingShown([hub("hub-a", [row("s-1", offered)])], mute)).toBe(false);
    expect(agentSettingShown([hub("hub-a", [row("s-1", { ...offered, notificationsMuted: true })])], mute))
      .toBe(true);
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
    for (const code of ["unknown", "invalid_request", null] as const) {
      expect(agentSettingRefusalText(code), String(code)).toBe("The computer did not change the setting.");
    }
  });
});
