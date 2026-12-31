// An Agent's launch settings as one window learned them from the backend, told
// to the others: each window keeps its own copy, so a pick in Work's box
// shows in the Agent's pane in another window, and the other way round
// (#4171).
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import { recordAgentLaunchPresentation } from "@/lib/agents/terminalLaunchPresentation";
import { isProviderPermissionMode } from "@/lib/ipc/dureAgentRuntime";
import { parseDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { asRecord } from "@/lib/payloadGuards";
import {
	currentWindowLabel,
	hearWindows,
	tellWindows,
} from "@/lib/platform/windowBroadcast";
import { parsePendingNativeRehost } from "../../../cli/lib/contracts/agent-runtime.mjs";
import { useStore } from "@/store";
import {
	isProviderEffortSelection,
	isProviderModelSelection,
} from "../../../cli/lib/contracts/provider-launch-selection.mjs";

export const LAUNCH_PRESENTATION_EVENT = "agent:launch-settings";

interface ToldLaunchPresentation {
	readonly agentId: string;
	readonly presentation: AgentRuntimeLaunchPresentation;
}

/** The launch settings another window told of, when they read as ones. */
export function readLaunchPresentation(
	value: unknown,
): ToldLaunchPresentation | undefined {
	const told = asRecord(value);
	const presentation = asRecord(told?.presentation);
	const selection = asRecord(presentation?.launchSelection);
	const routeAuthority = parseDureBackendRouteAuthority(
		presentation?.routeAuthority,
	);
	if (
		typeof told?.agentId !== "string" ||
		typeof presentation?.ownerKey !== "string" ||
		!Number.isSafeInteger(presentation.selectionRevision) ||
		!routeAuthority ||
		!selection ||
		!(selection.model === null || isProviderModelSelection(selection.model)) ||
		!(
			selection.effort === null || isProviderEffortSelection(selection.effort)
		) ||
		!isProviderPermissionMode(selection.permissionMode)
	) {
		return undefined;
	}
	return {
		agentId: told.agentId,
		presentation: {
			ownerKey: presentation.ownerKey,
			pendingNativeRehost: parsePendingNativeRehost(presentation.pendingNativeRehost),
			...(presentation.resumeFromPreference === "summary" || presentation.resumeFromPreference === "full"
				? { resumeFromPreference: presentation.resumeFromPreference } : {}),
			routeAuthority,
			selectionRevision: presentation.selectionRevision as number,
			launchSelection: {
				model: selection.model as string | null,
				effort: selection.effort as string | null,
				permissionMode: selection.permissionMode,
			},
		},
	};
}

/** Tells the other windows each launch settings this one learns, and records
 * what they tell, until the returned stop. */
export function shareLaunchPresentations(): () => void {
	const own = currentWindowLabel();
	/** What was heard is not told again. */
	let hearing = false;
	const stopTelling = useStore.subscribe((state, previous) => {
		const told = state.agentRuntimeLaunchPresentation;
		const before = previous.agentRuntimeLaunchPresentation;
		if (hearing || told === before) return;
		for (const [agentId, presentation] of Object.entries(told)) {
			if (presentation !== before[agentId])
				tellWindows(LAUNCH_PRESENTATION_EVENT, { agentId, presentation });
		}
	});
	const stopHearing = hearWindows(
		LAUNCH_PRESENTATION_EVENT,
		readLaunchPresentation,
		(window, { agentId, presentation }) => {
			const { agents, projects } = useStore.getState();
			const known = resolveBackendAgentTarget(
				agents,
				projects,
				agentId,
				presentation.routeAuthority.profileId,
			);
			if (window === own || known.kind !== "match") return;
			hearing = true;
			try {
				recordAgentLaunchPresentation(agentId, presentation);
			} finally {
				hearing = false;
			}
		},
	);
	return () => {
		stopTelling();
		stopHearing();
	};
}
