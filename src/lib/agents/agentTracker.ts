import { notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

/**
 * Project Host-owned semantic runtime reports into this window's agent
 * activity. The caller owns this one app-lifetime subscription; the main
 * window alone counts the work time (installAgentWorkTimeStats).
 *
 * The exit notification is a transition, not an observation: it fires only
 * when this app lifetime had the agent as connecting, working or waiting and
 * the Host now reports the process gone. A first observation that is already
 * exited (reload, adopting a dead session) and a newer epoch of a session the
 * store already holds as exited (reattach converging to the exit fact) are
 * baselines, the same rule agentAttentionWatch applies to its episodes.
 */
export function installAgentTracker(): () => void {
	return useStore.subscribe((state, previous) => {
		if (state.sessionAgentRuntimeState === previous.sessionAgentRuntimeState) {
			return;
		}
		for (const [sessionId, runtime] of Object.entries(
			state.sessionAgentRuntimeState,
		)) {
			const prior = previous.sessionAgentRuntimeState[sessionId];
			if (prior === runtime) continue;

			const agent = state.agents.find(
				(candidate) => candidate.sessionId === sessionId,
			);
			if (runtime.lifecycle === "exited") {
				if (agent) {
					const knownActivity = state.agentActivity[agent.id];
					const observedAlive =
						knownActivity !== undefined && knownActivity !== "exited";
					state.setAgentActivity(agent.id, "exited");
					if (observedAlive) {
						void notifyAgentEvent(
							agent.id,
							"exited",
							t("app.notifications.agentProcessExited"),
						);
					}
				}
				continue;
			}

			if (!agent) continue;
			if (runtime.activity === "working") {
				state.setAgentActivity(agent.id, "working");
				continue;
			}

			state.setAgentActivity(agent.id, "waiting");
		}
	});
}
