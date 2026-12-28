// The change of an Agent's launch settings that this window runs, one per
// Agent: its pane, Work's box and the quick message box show the same change
// under way and the same failure, whichever of them asked for it (#4171).
import { create } from "zustand";
import { agentLaunchKey } from "@/lib/agents/agentLaunchHolds";
import type { AgentRuntimeLaunchPresentation } from "@/lib/agents/agentRuntimeLaunchPresentation";
import {
	type AgentRuntimeLaunchExpectation,
	type AgentRuntimeLaunchFailure,
	type AgentRuntimeLaunchSelectionUpdateV1,
	type AgentRuntimeLaunchSwitchOptions,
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

/** The action under way or failed, by `agentLaunchKey`. One that did what it
 * was asked has nothing left to say, and is gone. */
export const useAgentLaunchActions = create<
	Readonly<Record<string, AgentLaunchAction>>
>(() => ({}));

let lastRequest = 0;

const actionOf = (key: string): AgentLaunchAction | undefined =>
	useAgentLaunchActions.getState()[key];

function setAction(key: string, action: AgentLaunchAction | undefined) {
	const { [key]: _, ...others } = useAgentLaunchActions.getState();
	useAgentLaunchActions.setState(
		action ? { ...others, [key]: action } : others,
		true,
	);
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

export function dismissAgentLaunchError(key: string): void {
	if (actionOf(key)?.error) setAction(key, undefined);
}

/** Changes an Agent's launch settings for the surface that asks. A newer
 * change takes the place of an older one, whose outcome then goes unsaid. */
export async function switchAgentLaunchSelection(
	target: {
		readonly agentId: string;
		/** The Agent's backend, where the surface knows it. */
		readonly backendProfileId?: string;
		getAgent(): Agent | undefined;
	},
	update: AgentRuntimeLaunchSelectionUpdateV1,
	expected?: AgentRuntimeLaunchExpectation,
	options?: AgentRuntimeLaunchSwitchOptions,
): Promise<PaneActionExecution> {
	const { agentId, backendProfileId, getAgent } = target;
	const committed = () =>
		useStore.getState().agentRuntimeLaunchPresentation[agentId];
	const ownerKey = () => {
		const agent = getAgent();
		return agent ? agentRuntimePresentationOwnerKey(agent) : null;
	};
	const asked = getAgent();
	const key = asked ? agentLaunchKey(asked) : agentId;
	const request = ++lastRequest;
	const startedBy = ownerKey();
	const boundary = committed();
	setAction(key, {
		request,
		ownerKey: startedBy,
		...(boundary?.ownerKey === startedBy ? { boundary } : {}),
		switching: true,
		...(options?.inPlace ? { inPlace: true } : {}),
		error: null,
	});
	/** This change's action, while no newer one took its place. */
	const own = () => {
		const action = actionOf(key);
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
				update,
				expected,
				...(options?.goesOn && { goesOn: options.goesOn }),
				isCurrent,
			},
			{
				onSourceProjection: (source) => {
					const action = own();
					if (!action) return;
					setAction(key, {
						...action,
						ownerKey: source.ownerKey,
						boundary: source,
					});
				},
			},
		);
		if (own()) setAction(key, undefined);
		return result;
	} catch (error) {
		const action = own();
		if (action) {
			// Kept until dismissed or the settings move on, also where no
			// surface shows the Agent now.
			setAction(
				key,
				isCurrent()
					? {
							...action,
							switching: false,
							error: agentRuntimeLaunchFailure(error, options?.permission),
						}
					: undefined,
			);
		}
		return agentRuntimeLaunchRejected(error);
	}
}
