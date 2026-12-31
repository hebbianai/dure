import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { withAgentPinCarried } from "@/lib/agents/agentPin";
import { projectAgentRuntimeLaunchPresentation, sameLaunchSelection } from "@/lib/agents/agentRuntimeLaunchPresentation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { AgentRuntimeActionProjectionV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import type { useStore } from "@/store";
import type { Agent } from "@/types";

type AgentRuntimeStoreState = ReturnType<typeof useStore.getState>;

/** Work can show the same agent id on two backends. Keep each warning
 * with its own selection, including on a reconnect to the same terminal. */
function scheduleNoticePatch(
	state: AgentRuntimeStoreState,
	current: Agent,
	projected: Agent,
	transition: AgentRuntimeActionProjectionV1,
) {
	const notices = state.sessionScheduleNotices;
	const from = agentBackendProfileId(current);
	const next = transition.interactionProfile === "native_cli" && transition.scheduleNotice;
	if (!next && !notices[current.sessionId]?.[from]) return {};
	const sessions = { ...notices };
	const remaining = omitRecord(notices[current.sessionId] ?? {}, from);
	if (Object.keys(remaining).length) sessions[current.sessionId] = remaining;
	else delete sessions[current.sessionId];
	if (next) {
		sessions[projected.sessionId] = {
			...sessions[projected.sessionId],
			[transition.routeAuthority.profileId]: {
				...next,
				ownerKey: agentRuntimePresentationOwnerKey(projected),
				routeAuthority: transition.routeAuthority,
				selectionRevision: transition.selectionRevision,
			},
		};
	}
	return { sessionScheduleNotices: sessions };
}

/** Projects one committed runtime generation into the IDE store. The backend
 * transition remains authoritative; this only removes presentation records
 * owned by the retired terminal generation. */
export function agentRuntimeTransitionStatePatch(
	state: AgentRuntimeStoreState,
	current: Agent,
	projected: Agent,
	transition: AgentRuntimeActionProjectionV1,
): Partial<AgentRuntimeStoreState> {
	const incoming = {
		ownerKey: agentRuntimePresentationOwnerKey(projected),
		routeAuthority: transition.routeAuthority,
		selectionRevision: transition.selectionRevision,
		launchSelection: transition.launchSelection,
		resumeFromPreference: transition.interactionProfile === "native_cli" ? transition.resumeFromPreference : undefined,
		pendingNativeRehost: "state" in transition ? transition.pendingNativeRehost : undefined,
	};
	const launchPresentation = projectAgentRuntimeLaunchPresentation(
		state.agentRuntimeLaunchPresentation[current.id],
		incoming,
	);
	// Order the complete projection, not only its launch controls.
	if (
		launchPresentation !== incoming &&
		launchPresentation.selectionRevision > incoming.selectionRevision
	) {
		return {};
	}
	// The same selection can gain provider observations (e.g. the first
	// conversation ID), but cannot repeat launch cleanup over later UI intent.
	const sameSelection =
		sameLaunchSelection(state.agentRuntimeLaunchPresentation[current.id], incoming) &&
		launchPresentation.ownerKey === agentRuntimePresentationOwnerKey(current);
	// On reload the presentation cache is empty. A change this app saved for
	// the agent's backend before the backend kept such changes itself still
	// names its source selection: hydration must not drop it before it is
	// handed over (agentRuntimeAtRestHandOver). Goes with that file in 0.3.72.
	const pending = current.pendingCredentialSwitch;
	const samePendingSource =
		pending?.sourceSelectionRevision === incoming.selectionRevision &&
		incoming.ownerKey === agentRuntimePresentationOwnerKey(current);
	// A read of the backend's projection names the change it keeps for the
	// agent's rest, or says there is none. A receipt alone says nothing of
	// it: the backend carries that change over its own changes (#3902).
	const atRest = "state" in transition ? transition.atRest : current.atRest;
	const read = projected.atRest === atRest ? projected : { ...projected, atRest };
	const selected = sameSelection
		? {
				...read,
				pendingCmd: current.pendingCmd,
				pendingCredentialSwitch: current.pendingCredentialSwitch,
				skipPermissions: current.skipPermissions,
			}
		: samePendingSource
			? { ...read, pendingCredentialSwitch: pending }
			: read;
	const agents = state.agents.map((agent) =>
		agent === current ? selected : agent,
	);
	// A transition to another backend takes the agent's pin along: the pin is
	// kept under the backend that runs the agent (agentPin).
	const pinnedPanes = withAgentPinCarried(state.pinnedPanes, current, selected);
	const presentation = {
		...(pinnedPanes === state.pinnedPanes ? {} : { pinnedPanes }),
		...scheduleNoticePatch(state, current, selected, transition),
	};
	const agentRuntimeLaunchPresentation =
		launchPresentation === state.agentRuntimeLaunchPresentation[current.id]
			? state.agentRuntimeLaunchPresentation
			: {
					...state.agentRuntimeLaunchPresentation,
					[current.id]: launchPresentation,
				};
	// A committed runtime replaces any change that was parked for repair,
	// which is kept for the Agent that this ID finds first.
	const agentRuntimeRepair =
		state.agents.find((agent) => agent.id === current.id) === current
			? omitRecord(state.agentRuntimeRepair, current.id)
			: state.agentRuntimeRepair;
	const currentProfile = current.interactionProfile?.kind ?? "native_cli";
	const retiredSessionId =
		currentProfile !== transition.interactionProfile ||
		(transition.interactionProfile === "native_cli" &&
			current.sessionId !== transition.sessionId)
			? current.sessionId
			: undefined;
	const retiredProjection = retiredSessionId
		? {
				sessionAgentRuntimeObservers: omitRecord(
					state.sessionAgentRuntimeObservers,
					retiredSessionId,
				),
				sessionAgentRuntimeState: omitRecord(
					state.sessionAgentRuntimeState,
					retiredSessionId,
				),
				sessionCwd: omitRecord(state.sessionCwd, retiredSessionId),
				sessionAgent: omitRecord(state.sessionAgent, retiredSessionId),
				sessionTitle: omitRecord(state.sessionTitle, retiredSessionId),
				sessionActivity: omitRecord(
					state.sessionActivity,
					retiredSessionId,
				),
			}
		: {};
	if (transition.interactionProfile !== "native_cli") {
		return {
			agents,
			...presentation,
			agentRuntimeLaunchPresentation,
			agentRuntimeRepair,
			...retiredProjection,
		};
	}
	const sessionCwd = {
		...state.sessionCwd,
		...(retiredProjection.sessionCwd ?? {}),
	};
	if (retiredSessionId) delete sessionCwd[retiredSessionId];
	sessionCwd[transition.sessionId] = projected.worktreePath;
	return {
		agents,
		...presentation,
		agentRuntimeLaunchPresentation,
		agentRuntimeRepair,
		...retiredProjection,
		sessionCwd,
		...(sameSelection
			? {}
			: {
					agentActivity: {
						...state.agentActivity,
						[current.id]: "connecting" as const,
					},
				}),
	};
}

function omitRecord<T>(record: Record<string, T>, key: string) {
	if (!(key in record)) return record;
	const next = { ...record };
	delete next[key];
	return next;
}
