import { inspectHmuxSessionExact } from "@/lib/hmux/identity/exactHmuxSessionInspection";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import { localShellRuntime, shellHasAgent } from "./paneLayoutOrder";
import { hmux } from "@/lib/ipc";
import { asRecord } from "@/lib/payloadGuards";
import { isTerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import {
	normalizePersistedPaneDefinition,
	paneContentComponent,
} from "@/lib/workspace/layout/persistedPaneLayout";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { closePanelById } from "@/lib/workspace/pane/paneCloseCoordinator";

export interface PaneCloseTarget {
	desktopId: string;
	panelId: string;
	kind: string;
	component?: string;
	agentId?: string;
	hidden?: boolean;
	localShellRuntime?: ReturnType<typeof localShellRuntime>;
	sourceEpoch?: string;
	sourceSessionId?: string;
	sourceWorkspaceId?: string;
}

/** Check inside the coordinator transaction. In particular, a conversion
 * between opening the menu and confirming must never stop the new agent. */
function stillMatches(item: PaneCloseTarget, raw: unknown) {
	const panel = asRecord(normalizePersistedPaneDefinition(item.panelId, raw));
	const component = paneContentComponent(panel);
	if (!component || (item.component && component !== item.component))
		return false;
	const params = asRecord(panel?.params);
	const binding = params?.binding;
	if (item.kind === "agent" || item.agentId) {
		return (
			component === "agent" &&
			agentIdFromPaneParameters(params) === item.agentId &&
			!(
				isTerminalPaneBindingV1(binding) &&
				binding.runtime === "hmux_standalone_v1"
			)
		);
	}
	if (component === "agent" || agentIdFromPaneParameters(params)) return false;
	if (!isTerminalPaneBindingV1(binding))
		return !item.localShellRuntime && !item.sourceSessionId;
	const runtime = localShellRuntime(component, binding);
	const claimed =
		runtime &&
		shellHasAgent(
			useStore.getState().agents,
			binding.sessionId,
			binding.workspaceId,
		);
	// A stale standalone view must never request graceful departure for
	// a newly registered agent. Wait for the converted panel instead.
	if (claimed && runtime === "hmux_standalone_v1") return false;
	return (
		binding.sessionId === item.sourceSessionId &&
		binding.workspaceId === item.sourceWorkspaceId &&
		(!params?.sessionId || params.sessionId === binding.sessionId) &&
		(claimed ? undefined : runtime) === item.localShellRuntime &&
		(binding.runtime !== "hmux_managed_v1" ||
			binding.stopFence?.terminalEpoch === item.sourceEpoch)
	);
}

function currentShell(item: PaneCloseTarget) {
	const state = useStore.getState();
	const live = getDockview(item.desktopId);
	const layout = live ? live.toJSON() : state.layouts[item.desktopId];
	const raw = asRecord(asRecord(layout)?.panels)?.[item.panelId];
	return stillMatches(item, raw);
}

/** Do not remove the last visible handle on a program until the Host has
 * confirmed its end. A lookup error is not proof of exit. */
async function endLocalShell(item: PaneCloseTarget) {
	const {
		sourceSessionId: sessionId,
		sourceWorkspaceId: workspaceId,
		localShellRuntime: runtime,
	} = item;
	if (
		!sessionId ||
		!workspaceId ||
		item.kind !== "term" ||
		item.agentId ||
		!currentShell(item)
	)
		return false;
	const session = await inspectHmuxSessionExact({ sessionId, workspaceId });
	if (!currentShell(item)) return false;
	if (!session) return true;
	if (item.sourceEpoch && item.sourceEpoch !== session.terminalEpoch)
		return false;
	const { sessionClass, terminalEpoch, lifecycle } = session;
	if (lifecycle === "exited") return true;
	if (
		!sessionClass ||
		(runtime !== "hmux_session_v1" &&
			sessionClass !==
				(runtime === "hmux_managed_v1" ? "managed" : "standalone"))
	)
		return false;
	if (lifecycle !== "ready" || !terminalEpoch) return false;
	await hmux.terminateExact(
		sessionId,
		workspaceId,
		terminalEpoch,
		sessionClass,
	);
	return true;
}

/** Another window's save rebuilds these records, so they are compared by what
 * they say. A pane hidden again in the meantime keeps its new record. */
function sameHiding(
	now: { desktopId: string; at: number } | undefined,
	then: { desktopId: string; at: number } | undefined,
) {
	return (
		now !== undefined && now.at === then?.at && now.desktopId === then.desktopId
	);
}

async function closeView(item: PaneCloseTarget) {
	const { panelId, desktopId, agentId } = item;
	const agents = useHiddenPanes.getState();
	const files = useHiddenFilePanes.getState();
	const hidden = agentId ? agents.hidden[agentId] : files.hidden[panelId];
	if (
		item.hidden &&
		(hidden?.desktopId !== desktopId ||
			("paneId" in hidden && hidden.paneId !== panelId))
	)
		return false;

	if (item.localShellRuntime && !(await endLocalShell(item))) return false;
	const receipt = await closePanelById(panelId, desktopId, (raw) =>
		stillMatches(item, raw),
	);
	// A hidden floating view may have only its restore record left.
	if (item.hidden) {
		if (agentId && sameHiding(useHiddenPanes.getState().hidden[agentId], hidden))
			agents.clearHidden(agentId);
		if (
			!agentId &&
			sameHiding(useHiddenFilePanes.getState().hidden[panelId], hidden)
		)
			files.clearHidden(panelId);
		return true;
	}
	return receipt !== null;
}

export async function closeSpacePanes(items: readonly PaneCloseTarget[]) {
	const failed: PaneCloseTarget[] = [];
	for (const item of items) {
		try {
			if (!(await closeView(item))) failed.push(item);
		} catch {
			failed.push(item);
		}
	}
	return { failed };
}
