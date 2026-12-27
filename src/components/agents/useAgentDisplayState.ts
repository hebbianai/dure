// Read the one display-state projection shared by pane chrome, Spaces, and
// notifications. The attention watcher owns its interpretation.

import { useStore } from "@/store";
import { isAgentUnread, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
  type AgentDisplayState,
  presentedAgentDisplayState,
} from "@/lib/agents/agentStateModel";
import type { Agent } from "@/types";

export function useAgentDisplayState(agent: Agent): {
  state: AgentDisplayState;
  /** Distinguishes an observed exit from the unobserved display default. */
  observed: boolean;
  unread: boolean;
} {
  // Before the app-lifetime watcher publishes its first projection, present
  // the registry lifecycle the store holds; the unobserved default lives in
  // presentedAgentDisplayState with every other surface.
  const activity = useStore((s) => s.agentActivity[agent.id]);
  const resolved = useAgentAttention((s) => s.displayStates[agent.id]);
  const unread = useAgentAttention((s) => isAgentUnread(s, agent.id));
  return {
    state: presentedAgentDisplayState(resolved, activity),
    observed: resolved !== undefined || activity !== undefined,
    unread,
  };
}

/** Store wiring for the native reply presentation shared by docked and
 * detached panes. Host state remains the same observation used by the chrome. */
export function useNativeAgentResponseState(agent: Agent) {
  const enabled = useStore((s) => s.uiPrefs.agentFinalResponseOnly === true);
  const runtime = useStore((s) => s.sessionAgentRuntimeState[agent.sessionId]);
  // The pane's remembered observer view lives on the Agent record.
  const view =
    useStore(
      (s) => s.agents.find((candidate) => candidate.id === agent.id)?.nativeView,
    ) ??
    agent.nativeView ??
    "terminal";
  return { enabled, runtime, view, ...useAgentDisplayState(agent) };
}
