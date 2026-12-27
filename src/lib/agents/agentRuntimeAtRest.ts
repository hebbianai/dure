// The change that waits for an agent's rest (#3902), as this app reads it
// and asks for it. Its owner is the agent's backend, which keeps at most one
// per agent, applies it itself and shows it in the runtime projection
// (`Agent.atRest`). A terminal agent with no backend switch has this app's
// own intent instead (`Agent.pendingCredentialSwitch`). Everything that shows
// a waiting change, or orders work around one, reads it here.

import type { AgentRuntimeLaunchSelectionUpdateV1 } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/agents/agentRuntimeLaunchSelectionTypes";
import type { AgentRuntimeAtRestV1 } from "@/lib/agents/agentRuntimeAtRestTypes";
import {
	backendProfileDeclares,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import { savedForBackend } from "@/lib/sessions/credentials/deferredCredentialSwitch";
import type { Agent } from "@/types";
import {
	AGENT_RUNTIME_AT_REST_CAPABILITY,
	agentRuntimeLaunchSelectionWith,
	parseAgentRuntimeAtRest,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

/** What a backend lists when it keeps a change for the agent's rest instead
 * of refusing it while the agent is busy. */
export const AT_REST_CAPABILITY = AGENT_RUNTIME_AT_REST_CAPABILITY;

/** Whether `profileId`'s backend keeps a change for an agent's rest, as this
 * computer pinned that backend. One that can't be told keeps none: it gets
 * the request it gets today, and its busy answer is shown as busy. */
export async function backendWaitsForRest(
	profileId: string | undefined,
	list: typeof listDureBackendProfilesIfAny = listDureBackendProfilesIfAny,
): Promise<boolean> {
	if (profileId === undefined) return false;
	try {
		return backendProfileDeclares(profileId, await list(), AT_REST_CAPABILITY);
	} catch {
		return false;
	}
}

/** A saved `atRest`, or none for anything this build can't read. */
export const normalizeAgentRuntimeAtRest: (
	value: unknown,
) => AgentRuntimeAtRestV1 | undefined = parseAgentRuntimeAtRest;

/** Both come from the one reader, so equal changes are written alike. */
export function sameAgentRuntimeAtRest(
	left: AgentRuntimeAtRestV1 | undefined,
	right: AgentRuntimeAtRestV1 | undefined,
): boolean {
	return (
		left === right ||
		(left !== undefined &&
			right !== undefined &&
			JSON.stringify(left) === JSON.stringify(right))
	);
}

/** One chosen value. A null `id` is the provider's own default. */
interface ChosenValue {
	readonly id: string | null;
}

export interface AgentWaitingChange {
	/** Names this exact change. A request built on it names it, so two
	 * clients can't overwrite each other unseen. */
	readonly id: string;
	/** Who keeps and applies it. */
	readonly owner: "backend" | "app";
	/** Only the parts the person changed. */
	readonly account?: ChosenValue;
	readonly model?: ChosenValue;
	readonly effort?: ChosenValue;
	/** It moves a terminal agent into Chat. */
	readonly chat?: true;
	/** The stop its agent is told to go on from once it applied, by its
	 * backend's ID (#4621). */
	readonly goesOnFrom?: string;
	/** Why it ended without applying. One without a cause waits. */
	readonly cause?: string;
}

type WaitingSource = Partial<Pick<Agent, "atRest" | "pendingCredentialSwitch">>;

/** The change kept for `agent`'s rest, or the one that ended without
 * applying and still shows why. */
export function agentWaitingChange(
	agent: WaitingSource | undefined,
): AgentWaitingChange | undefined {
	const kept = agent?.atRest;
	if (kept) {
		const { account, model, effort, interactionProfile } = kept.choice;
		return {
			id: kept.changeId,
			owner: "backend",
			...(account && { account }),
			...(model && { model }),
			...(effort && { effort }),
			...(interactionProfile === "structured_protocol" && {
				chat: true as const,
			}),
			...(kept.goesOnFrom !== undefined && { goesOnFrom: kept.goesOnFrom }),
			...(kept.cause !== undefined && { cause: kept.cause }),
		};
	}
	const intent = agent?.pendingCredentialSwitch;
	// One saved for a backend before the update is on its way there.
	if (!intent || savedForBackend(intent)) return undefined;
	return {
		id: intent.requestId,
		owner: "app",
		account: { id: intent.targetCredentialId },
		...(intent.lastError !== undefined && { cause: intent.lastError }),
	};
}

/** The account switch that waits for an agent's rest, as its account control
 * and the phone draw it. One with `lastError` ended without applying. */
export interface PendingAccountSwitch {
	readonly requestId: string;
	readonly targetCredentialId: string | null;
	readonly lastError?: string;
}

/** A model, an effort or a move into Chat that keeps the account is not an
 * account switch: their own controls show those. */
export function pendingAccountSwitch(
	agent: WaitingSource | undefined,
): PendingAccountSwitch | undefined {
	const change = agentWaitingChange(agent);
	if (!change?.account) return undefined;
	return {
		requestId: change.id,
		targetCredentialId: change.account.id,
		...(change.cause !== undefined && { lastError: change.cause }),
	};
}

/** A change that still waits: one that ended only shows why. */
export function agentChangeWaits(agent: WaitingSource | undefined): boolean {
	const change = agentWaitingChange(agent);
	return change !== undefined && change.cause === undefined;
}

/** The model and effort `source` runs with a waiting choice over them, as
 * the CLI lays them over too. */
export const launchSelectionWith: (
	change: Pick<AgentWaitingChange, "model" | "effort"> | undefined,
	source: DureAgentRuntimeLaunchSelectionV1,
) => DureAgentRuntimeLaunchSelectionV1 = agentRuntimeLaunchSelectionWith;

/** What the person does to the change that waits. A part left out stays as
 * it waits; `"drop"` takes it out. */
export interface AgentWaitingChangeEdit {
	readonly account?: ChosenValue | "drop";
	readonly settings?: AgentRuntimeLaunchSelectionUpdateV1 | "drop";
	readonly chat?: true | "drop";
	/** With `settings`: the agent goes on from its limit with them. */
	readonly goesOn?: true;
}

export interface AgentWaitingChangeRequest {
	readonly targetInteractionProfile: "preserve" | "structured_protocol";
	/** Absent when the agent stays on the login it runs on. An account that
	 * already waited keeps what its person agreed to when they asked for it:
	 * its backend holds that, and no client sends it again. */
	readonly account?: ChosenValue;
	/** Absent when the agent keeps the model and effort it runs on. */
	readonly targetLaunchSelectionUpdate?: AgentRuntimeLaunchSelectionUpdateV1;
	/** The waiting change this request was built on, which it replaces. */
	readonly replaces?: string;
	/** The agent is told to go on from its limit once the change applied. */
	readonly goesOn?: true;
}

/** One request for everything that is to wait: what already waits at the
 * agent's backend, with the person's edit over it. The backend keeps one
 * change per agent, so a new pick is sent with the rest, and taking a part
 * out is the same request built without it. A change that ended is not
 * carried on: the new request replaces it. Built with no edit, it is the
 * whole waiting change, as **Apply now** sends it, and `again` is that
 * action on a change that ended: it asks for the same choice once more. */
export function waitingChangeRequest(
	change: AgentWaitingChange | undefined,
	edit: AgentWaitingChangeEdit = {},
	again = false,
): AgentWaitingChangeRequest {
	const kept = change?.owner === "backend" ? change : undefined;
	const waits = kept?.cause === undefined || again ? kept : undefined;
	const account =
		edit.account === "drop" ? undefined : (edit.account ?? waits?.account);
	const chat = edit.chat === "drop" ? false : (edit.chat ?? waits?.chat === true);
	const waitingSettings =
		edit.settings !== "drop" && (waits?.model || waits?.effort)
			? waits
			: undefined;
	const update = edit.settings === "drop" ? undefined : edit.settings;
	// The wish belongs to the model it was asked with: another pick ends it.
	const goesOn = update ? edit.goesOn : waitingSettings?.goesOnFrom !== undefined || undefined;
	return {
		targetInteractionProfile: chat ? "structured_protocol" : "preserve",
		...(account && { account }),
		...((waitingSettings || update) && {
			targetLaunchSelectionUpdate: (source) => {
				const base = launchSelectionWith(waitingSettings, source);
				return update ? update(base) : base;
			},
		}),
		...(kept && { replaces: kept.id }),
		...(goesOn && { goesOn }),
	};
}

/** Whether a waiting change that goes on from `from` tells its agent at
 * `stop`, the stop a card shows. The backend names a terminal's stop with the
 * terminal's epoch before it. An agent that worked since stands at another
 * one, and is told nothing. */
export const waitingChangeTellsAt = (from: string | undefined, stop: string): boolean =>
	from === stop || from?.endsWith(`:${stop}`) === true;

/** Whether `request` asks for anything: one that asks for nothing only
 * removes the change it replaces. */
export function waitingChangeAsks(request: AgentWaitingChangeRequest): boolean {
	return (
		request.account !== undefined ||
		request.targetLaunchSelectionUpdate !== undefined ||
		request.targetInteractionProfile === "structured_protocol"
	);
}
