// Which agents only a person can move forward, and why — the ONE authority.
// The rail badge, Next up, the Dock badge and the Spaces rollups all read the
// map this module derives; a second inline rule would let them disagree.
// Work's rows and the counts that lead to them hold an exit only while the
// person's message waits for its agent (`workNeedsPerson`, #3407); the
// agent's own pane and Spaces keep its notice.
//
// "Needs a person" is limited to what only a person can resolve: an approval,
// an answer, a sign-in, an error, or a provider that exited on its own. An error the
// backend continues by itself after its usage limit resets needs no one
// while that wait lasts. Nothing here is
// persisted, answered or acknowledged. The module imports no store, i18n or
// React, so the phone's build can share it.
import {
	type AgentDisplayState,
	type RestingAfterFailure,
	shownAgentState,
} from "@/lib/agents/agentStateModel";

/** The needs of an agent that has not started. The app lists no agent for it,
 * so only Work adds them (`workNeedsPerson`): its start failed (#3532), or
 * waits for the person's answer about its folder (#3460). */
export type StartNeedReason = "start_failed" | "folder_trust";

export type NeedsPersonReason =
	| StartNeedReason
	| "approval"
	| "input"
	| "sign_in"
	| "error"
	| "unexpected_exit";

export interface NeedsPerson {
	readonly reason: NeedsPersonReason;
	/** When the wait began: the Host's exit time for an unexpected exit,
	 * otherwise when the Host, or else this window, saw it begin. Absent when
	 * it began unseen. */
	readonly sinceMs?: number;
	/** An unexpected exit at the provider's sign-in screen: signing in again
	 * is what the person can do. */
	readonly signIn?: true;
}

/** Agent id → why a person is needed. Agents that need no one are absent. */
export type NeedsPersonMap = ReadonlyMap<string, NeedsPerson>;

/** Display states that require a person (error · limit · blocked · input ·
 * signedOut). */
export const NEEDS_PERSON_DISPLAY_STATES: ReadonlySet<string> = new Set([
	"error",
	"limit",
	"blocked",
	"input",
	"signedOut",
]);

/** Whether an agent in this display state waits for a person: an approval,
 * a question or a dialog, a sign-in, or an error. Anything that acts on the
 * agent without asking (a conversion that stops its provider) must not run
 * through that wait. */
export function waitsForPerson(displayState: string | undefined): boolean {
	return displayState !== undefined && NEEDS_PERSON_DISPLAY_STATES.has(displayState);
}

/** Every display state that needs a person, named for the person. Covering
 * NEEDS_PERSON_DISPLAY_STATES exactly is a tested contract. */
export const NEEDS_PERSON_REASON_BY_STATE: Readonly<
	Partial<Record<AgentDisplayState, Exclude<NeedsPersonReason, "unexpected_exit" | StartNeedReason>>>
> = { blocked: "approval", input: "input", signedOut: "sign_in", error: "error", limit: "error" };

/** The runtime's typed cause for a managed provider that exited at its
 * sign-in screen. Copy keys on this code, never on the summary prose. */
const PROVIDER_EXITED_AT_SIGN_IN = "provider_exited_at_sign_in";

/** The Host's failure capsule: written only when a managed provider exited
 * on its own, never for a stop a person or the Host asked for. */
export interface NeedsPersonFailure {
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly terminalEpoch: string;
	readonly code: string;
	/** Unix milliseconds, as the Host's decimal string. */
	readonly occurredUnixMs?: string;
}

/** A Host session as the census reports it: its current terminal epoch and
 * the failure capsule it keeps, if any. */
export interface NeedsPersonSession {
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly terminalEpoch: string;
	readonly failure?: NeedsPersonFailure;
}

/** The failure capsule of this session's current terminal epoch. A capsule
 * left from an earlier epoch describes a process that has since been
 * replaced, so it says nothing about the agent now. */
export function currentEpochFailure(
	session: NeedsPersonSession | undefined,
): NeedsPersonFailure | undefined {
	const failure = session?.failure;
	return failure &&
		failure.sessionId === session.sessionId &&
		failure.workspaceId === session.workspaceId &&
		failure.terminalEpoch === session.terminalEpoch
		? failure
		: undefined;
}

/** How long an approval or a question of an agent that another agent started
 * is its lead's to answer, from when it began (#4149). */
const LEAD_ANSWERS_WITHIN_MS = 60_000;

/** The display states of a lead that takes no message now. One this window
 * can't read proves nothing, so it is not among them. */
const LEAD_CANNOT_ANSWER: ReadonlySet<AgentDisplayState> = new Set(["exited", "signedOut", "error", "limit"]);

export interface LeadRequest {
	readonly displayState: AgentDisplayState;
	/** The Host raised the wait itself, or the provider is stopped at a gate:
	 * only the person resolves it, in the terminal. */
	readonly onlyPerson: boolean;
	/** When the request began. */
	readonly beganAtMs: number;
	/** The agent that leads this one, if another agent started it and that
	 * lead is still listed. `resting`: a message wakes it. */
	readonly lead?: { readonly displayState: AgentDisplayState; readonly resting: boolean };
}

/** Until when a request is its lead's to answer, or undefined where the
 * person is needed as soon as it begins: no agent leads this one, its lead
 * can't take a message, or a lead can't resolve this wait (a sign-in, an
 * error, a dialog in the terminal). */
export function leadAnswersUntil({ displayState, onlyPerson, beganAtMs, lead }: LeadRequest): number | undefined {
	if ((displayState !== "blocked" && displayState !== "input") || onlyPerson || !lead) return undefined;
	if (LEAD_CANNOT_ANSWER.has(lead.displayState) && !lead.resting) return undefined;
	return beganAtMs + LEAD_ANSWERS_WITHIN_MS;
}

export interface NeedsPersonInput {
	readonly displayState?: string;
	/** Its open request is still its lead's to answer (`leadAnswersUntil`). */
	readonly waitsForLead?: boolean;
	/** The failure capsule of the agent's current terminal epoch, already
	 * matched by `currentEpochFailure`. */
	readonly failure?: NeedsPersonFailure;
	/** When a wait for a person began, as the Host or else this window saw
	 * it. */
	readonly waitingSinceMs?: number;
	/** When the backend's recovery continues the agent on its own after its
	 * usage limit resets, while it waits for that. */
	readonly continuesAtMs?: number;
}

/** Why a person is needed, if one is. An exit capsule for the current epoch
 * wins over the display state: the provider process it describes is gone,
 * so an approval or question it showed can no longer be answered. Any exit
 * kind counts, a clean exit code included: the Host writes no capsule for a
 * stop someone asked for. */
export function needsPersonOf(input: NeedsPersonInput): NeedsPerson | undefined {
	if (input.failure) {
		const sinceMs = unixMs(input.failure.occurredUnixMs);
		return {
			reason: "unexpected_exit",
			...(sinceMs === undefined ? {} : { sinceMs }),
			...(input.failure.code === PROVIDER_EXITED_AT_SIGN_IN
				? { signIn: true as const }
				: {}),
		};
	}
	const reason = waitsForPerson(input.displayState)
		? NEEDS_PERSON_REASON_BY_STATE[input.displayState as AgentDisplayState]
		: undefined;
	// The failed turn continues by itself; a question or an approval still
	// waits for a person, or first for the agent's lead.
	if (!reason || input.waitsForLead || (reason === "error" && input.continuesAtMs !== undefined)) {
		return undefined;
	}
	return input.waitingSinceMs === undefined
		? { reason }
		: { reason, sinceMs: input.waitingSinceMs };
}

/** The agent has not started, so the app lists none for it. */
export function neverStarted({ reason }: { readonly reason: string }): boolean {
	return reason === "start_failed" || reason === "folder_trust";
}

/** Its provider exited on its own, as its Host recorded, and not at its
 * sign-in screen: starting it again is what the person can do. */
export function exitedOnItsOwn(need: NeedsPerson | undefined): boolean {
	return need?.reason === "unexpected_exit" && need.signIn !== true;
}

export function needsPersonReason(
	input: NeedsPersonInput,
): NeedsPersonReason | undefined {
	return needsPersonOf(input)?.reason;
}

export interface NeedsPersonFacts {
	/** Local author id → when the oldest review still waiting was asked. */
	readonly reviewAskedMs?: ReadonlyMap<string, number>;
	/** The oldest app action awaiting this person on their computer. */
	readonly appAskedMs?: ReadonlyMap<string, number>;
	readonly displayStates: Readonly<Record<string, AgentDisplayState | undefined>>;
	readonly waitingSince: Readonly<Record<string, number | undefined>>;
	/** Agent id → its current-epoch failure capsule. */
	readonly failures: Readonly<Record<string, NeedsPersonFailure | undefined>>;
	/** Agent id → when its backend continues it after its limit resets. */
	readonly recoveryWaits?: Readonly<Record<string, number | undefined>>;
	/** The agents whose open request is still their lead's to answer. */
	readonly waitsForLead?: Readonly<Record<string, true | undefined>>;
	/** The agents that rest after a failed turn. */
	readonly restingAfterFailure?: Readonly<Record<string, RestingAfterFailure | undefined>>;
}

/** The needs-person map over the registered agents. Agents with no fact are
 * simply absent: missing facts never flag or exclude anyone. */
export function deriveNeedsPerson(
	agents: readonly { readonly id: string }[],
	facts: NeedsPersonFacts,
): NeedsPersonMap {
	const map = new Map<string, NeedsPerson>();
	for (const { id } of agents) {
		const need = needsPersonOf({
			displayState: shownAgentState(facts.displayStates[id] ?? "unknown", facts.restingAfterFailure?.[id]),
			failure: facts.failures[id],
			waitingSinceMs: facts.waitingSince[id],
			continuesAtMs: facts.recoveryWaits?.[id],
			waitsForLead: facts.waitsForLead?.[id],
		});
		const askedMs = facts.reviewAskedMs?.get(id);
		const appAskedMs = facts.appAskedMs?.get(id);
		// The agent's own requests come first. A review survives an exit,
		// even one Work would otherwise leave out.
		if (!need && appAskedMs !== undefined) {
			map.set(id, { reason: "approval", sinceMs: appAskedMs });
		} else if (askedMs !== undefined && (!need || exitedOnItsOwn(need))) {
			map.set(id, { reason: "input", sinceMs: askedMs });
		} else if (need) map.set(id, need);
	}
	return map;
}

export function sameNeedsPersonMap(left: NeedsPersonMap, right: NeedsPersonMap): boolean {
	if (left === right) return true;
	if (left.size !== right.size) return false;
	for (const [agentId, need] of left) {
		const other = right.get(agentId);
		if (
			!other ||
			other.reason !== need.reason ||
			other.sinceMs !== need.sinceMs ||
			other.signIn !== need.signIn
		) {
			return false;
		}
	}
	return true;
}

function unixMs(value: string | undefined): number | undefined {
	if (value === undefined || !/^\d+$/.test(value)) return undefined;
	const ms = Number(value);
	return Number.isSafeInteger(ms) ? ms : undefined;
}
