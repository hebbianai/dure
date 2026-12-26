// The change of an Agent's launch settings that this window runs, one per
// Agent: its pane, Work's box and the quick message box show the same change
// under way and the same failure, whichever of them asked for it (#4171).
import { create } from "zustand";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import {
	type AgentRuntimeLaunchExpectation,
	type AgentRuntimeLaunchFailure,
	type AgentRuntimeLaunchSelectionUpdateV1,
	agentRuntimeLaunchFailure,
	agentRuntimeLaunchRejected,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { requestAgentLaunchSelectionChange } from "@/lib/agents/agentRuntimeLaunchSelectionChange";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import type { PaneActionExecution } from "@/lib/workspace/pane/paneAction";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export interface AgentLaunchAction {
	readonly request: number;
	readonly ownerKey: string | null;
	readonly boundary?: AgentRuntimeLaunchPresentation;
	readonly switching: boolean;
	/** The switch is one the running runtime takes from its next turn. */
	readonly inPlace?: boolean;
	readonly error: AgentRuntimeLaunchFailure | null;
}

export const useAgentLaunchActions = create<
	Readonly<Record<string, AgentLaunchAction>>
>(() => ({}));

let lastRequest = 0;
/** How many surfaces show an Agent's action. */
const holders = new Map<string, number>();

const actionOf = (agentId: string): AgentLaunchAction | undefined =>
	useAgentLaunchActions.getState()[agentId];

function setAction(agentId: string, action: AgentLaunchAction | undefined) {
	const { [agentId]: _, ...others } = useAgentLaunchActions.getState();
	useAgentLaunchActions.setState(
		action ? { ...others, [agentId]: action } : others,
		true,
	);
}

/** What a settled action still has to say it says to the surfaces that show
 * it; with none left, a surface that opens later starts clean. */
function settle(agentId: string, action: AgentLaunchAction) {
	setAction(agentId, holders.has(agentId) ? action : undefined);
}

/** Shows the Agent's action on one more surface, until the returned stop. */
export function holdAgentLaunchAction(agentId: string): () => void {
	holders.set(agentId, (holders.get(agentId) ?? 0) + 1);
	return () => {
		const left = (holders.get(agentId) ?? 1) - 1;
		if (left > 0) {
			holders.set(agentId, left);
			return;
		}
		holders.delete(agentId);
		if (actionOf(agentId)?.switching === false) setAction(agentId, undefined);
	};
}

/** Whether `action` still speaks of the settings the Agent runs. */
export function agentLaunchActionIsCurrent(
	action: AgentLaunchAction | undefined,
	ownerKey: string | null,
	committed: AgentRuntimeLaunchPresentation | undefined,
): action is AgentLaunchAction {
	if (!action || action.ownerKey !== ownerKey) return false;
	const { boundary } = action;
	if (!boundary) return !committed || committed.ownerKey !== action.ownerKey;
	return (
		committed?.ownerKey === boundary.ownerKey &&
		committed.selectionRevision === boundary.selectionRevision &&
		sameDureBackendRouteAuthority(
			committed.routeAuthority,
			boundary.routeAuthority,
		)
	);
}

export function dismissAgentLaunchError(agentId: string): void {
	const action = actionOf(agentId);
	if (action?.error) setAction(agentId, { ...action, error: null });
}

/** Changes an Agent's launch settings for the surface that asks. A newer
 * change takes the place of an older one, whose outcome then goes unsaid. */
export async function switchAgentLaunchSelection(
	target: {
		readonly agentId: string;
		/** The Agent's backend, where the surface knows it. */
		readonly backendProfileId?: string;
		readonly panelId: string;
		getAgent(): Agent | undefined;
	},
	update: AgentRuntimeLaunchSelectionUpdateV1,
	expected?: AgentRuntimeLaunchExpectation,
	options?: { readonly inPlace?: boolean },
): Promise<PaneActionExecution> {
	const { agentId, backendProfileId, panelId, getAgent } = target;
	const committed = () =>
		useStore.getState().agentRuntimeLaunchPresentation[agentId];
	const ownerKey = () => {
		const agent = getAgent();
		return agent ? agentRuntimePresentationOwnerKey(agent) : null;
	};
	const request = ++lastRequest;
	const startedBy = ownerKey();
	const boundary = committed();
	setAction(agentId, {
		request,
		ownerKey: startedBy,
		...(boundary?.ownerKey === startedBy ? { boundary } : {}),
		switching: true,
		...(options?.inPlace ? { inPlace: true } : {}),
		error: null,
	});
	/** This change's action, while no newer one took its place. */
	const own = () => {
		const action = actionOf(agentId);
		return action?.request === request ? action : undefined;
	};
	const isCurrent = () => {
		const latest = ownerKey();
		return (
			latest !== null && agentLaunchActionIsCurrent(own(), latest, committed())
		);
	};
	try {
		const result = await requestAgentLaunchSelectionChange(
			{
				agentId,
				...(backendProfileId === undefined ? {} : { backendProfileId }),
				panelId,
				update,
				expected,
				isCurrent,
			},
			{
				onSourceProjection: (source) => {
					const action = own();
					if (!action) return;
					setAction(agentId, {
						...action,
						ownerKey: source.ownerKey,
						boundary: source,
					});
				},
			},
		);
		const action = own();
		if (action) settle(agentId, { ...action, switching: false });
		return result;
	} catch (error) {
		const action = own();
		if (action) {
			settle(agentId, {
				...action,
				switching: false,
				error: isCurrent() ? agentRuntimeLaunchFailure(error) : null,
			});
		}
		return agentRuntimeLaunchRejected(error);
	}
}
