import { describe, expect, it } from "vitest";
import { agentRemoveRefusalText, removableAgentOf } from "./agentRemove";
import type { HubSessions } from "./allSessions";
import { t } from "./i18n";

function hub(reachable: boolean, removable?: boolean, agentId?: string): HubSessions {
  return {
    hubId: "hub-1",
    hubLabel: "MacBook",
    reachable,
    sessions: [
      {
        session_id: "sess-1",
        workspace_id: "ws-1",
        terminal_epoch: "ep-1",
        lifecycle: "ready",
        ready: true,
        provider_id: "claude",
        box_id: "this-laptop",
        box_label: "MacBook",
        presentation: {
          ...(agentId ? { agentId } : {}),
          ...(removable !== undefined ? { removable } : {}),
        },
      } as HubSessions["sessions"][number],
    ],
  };
}

describe("removableAgentOf", () => {
  it("returns the removal target only when a reachable computer advertises removable", () => {
    expect(removableAgentOf([hub(true, true, "agent-1")], "sess-1", "worker-1")).toEqual({
      hubId: "hub-1",
      agentId: "agent-1",
      sessionId: "sess-1",
      title: "worker-1",
    });
    expect(removableAgentOf([hub(true, false, "agent-1")], "sess-1", "worker-1")).toBeUndefined();
    expect(removableAgentOf([hub(true, undefined, "agent-1")], "sess-1", "worker-1")).toBeUndefined();
    expect(removableAgentOf([hub(false, true, "agent-1")], "sess-1", "worker-1")).toBeUndefined();
    expect(removableAgentOf([hub(true, true, undefined)], "sess-1", "worker-1")).toBeUndefined();
  });

  it("maps refusal codes to localized user copy", () => {
    expect(agentRemoveRefusalText("source_retained")).toBe(t("agentRemove.refused.sourceRetained"));
    expect(agentRemoveRefusalText("agent_unknown")).toBe(t("agentRemove.refused.agentUnknown"));
    expect(agentRemoveRefusalText("screen_unreachable")).toBe(t("hub.refused.screenUnreachable"));
    expect(agentRemoveRefusalText(null)).toBe(t("agentRemove.refused.unknown"));
  });
});
