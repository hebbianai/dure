import { useCallback, useSyncExternalStore } from "react";
import {
	nativeRehostApplying,
	restartReadyAt,
} from "@/lib/agents/agentRuntimeLaunchPresentation";
import { clearRestartToast, sayRestart } from "@/lib/agents/agentRestartToast";
import { agentRuntimePaneActionOwnerKey } from "@/lib/agents/agentRuntimePaneAction";
import { t } from "@/lib/i18n";
import {
	finishManagedAgentRehost,
	restartInProgress,
	subscribeRestartProgress,
} from "@/lib/sessions/managed/managedAgentRehostConvergence";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";
import { useStore } from "@/store";
import type { Agent } from "@/types";

// One wakeup for the nearest visible deadline. This never reads the journal.
const deadlines = new Map<() => void, number>();
let timer: ReturnType<typeof setTimeout> | undefined;

function schedule() {
	clearTimeout(timer);
	if (!deadlines.size) return;
	const next = Math.min(...deadlines.values());
	timer = setTimeout(
		() => {
			for (const [notify, deadline] of deadlines) {
				if (deadline > Date.now()) continue;
				deadlines.delete(notify);
				notify();
			}
			schedule();
		},
		Math.max(0, next - Date.now()),
	);
}

export function useFinishAgentRestart(
	agent: Agent | undefined,
	paneId?: string,
) {
	const shown = useStore((state) => {
		const presentation =
			agent && state.agentRuntimeLaunchPresentation[agent.id];
		return agent && nativeRehostApplying(agent, presentation)
			? presentation
			: undefined;
	});
	const held = shown?.pendingNativeRehost;
	const deadline =
		shown && held?.state === "applying"
			? restartReadyAt(shown, held.startedAtMs)
			: undefined;
	const subscribe = useCallback(
		(notify: () => void) => {
			if (deadline === undefined || deadline <= Date.now()) return () => {};
			deadlines.set(notify, deadline);
			schedule();
			return () => {
				deadlines.delete(notify);
				schedule();
			};
		},
		[deadline],
	);
	const ready = useSyncExternalStore(
		subscribe,
		() => deadline !== undefined && Date.now() >= deadline,
	);
	const busy = useSyncExternalStore(
		subscribeRestartProgress,
		() => !!shown && restartInProgress(shown),
	);
	if (!agent || !shown) return undefined;
	const text = ready
		? t("agents.restart.unfinished")
		: t("agents.restart.restarting");
	return {
		text,
		action: ready ? t("agents.restart.finish") : undefined,
		busy,
		// Only a clear read of the same source can fall through to ordinary
		// Refresh. The session or conversation may have moved during inspection.
		refresh: async (): Promise<PaneActionExecution | undefined> => {
			const result = await finishManagedAgentRehost(agent, shown, "refresh");
			if (result === "applied") return { outcome: "applied" };
			if (result !== "changed") return { outcome: "pending" };
			const state = useStore.getState();
			const current = state.agents.find((one) => one.id === agent.id);
			const latest = state.agentRuntimeLaunchPresentation[agent.id];
			if (
				!current ||
				agentRuntimePaneActionOwnerKey(current) !==
					agentRuntimePaneActionOwnerKey(agent) ||
				latest?.ownerKey !== shown.ownerKey ||
				latest.pendingNativeRehost
			)
				return { outcome: "unchanged" };
			return undefined;
		},
		finish: async () => {
			if (restartInProgress(shown)) return;
			try {
				const result = await finishManagedAgentRehost(agent, shown);
				if (result === "applied") clearRestartToast(agent.id);
				if (result === "unchecked")
					sayRestart(agent.id, t("agents.restart.checkFailed"), paneId);
				if (result === "pending") sayRestart(agent.id, text, paneId);
			} catch (error) {
				sayRestart(
					agent.id,
					t("agents.restart.finishFailed", { error: String(error) }),
					paneId,
					true,
				);
			}
		},
	};
}
