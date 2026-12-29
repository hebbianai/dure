import { useCallback, useEffect, useRef, useState } from "react";
import {
	type AgentAccountChoices,
	useAgentAccountChoices,
} from "@/components/agents/useAgentAccountChoices";
import type { ProviderMoveOffer } from "@/components/agents/chat/useUsageLimitDecision";
import {
	isMoveAsking,
	isMoveAtLimit,
	isOccupiedFolderFailure,
	isSwitchNotFailed,
	isSwitchUnconfirmed,
	switchMayWorkAgain,
} from "@/lib/agents/accountSwitchFailure";
import { isProjectAccountsNotAllowed } from "@/lib/ipc/dureProjectAccounts";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { asksBackendForMove, backendMovesAgent, providerMoveTarget } from "@/lib/agents/providerMove";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { type HandoffTarget, usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import type { AccountProfile, Agent, Project, Provider } from "@/types";

/** The provider `agent` can go on with as the same agent (#2857), and its
 * logins there: none while its own logins or its permission mode are unread,
 * which would read as none with room. A login in a recovery group moves only
 * inside its group (#4643). */
export function useProviderMoveLogins(
	agent: Agent,
	{
		accounts,
		project,
		own,
		currentCredentialId,
		permissionMode,
		atRest = false,
	}: {
		readonly accounts: AccountProfile[];
		readonly project: Project | undefined;
		readonly own: Pick<AgentAccountChoices, "backend" | "inRecoveryGroup">;
		readonly currentCredentialId: string | undefined;
		/** The agent's mode, none while it isn't read. */
		readonly permissionMode: DureProviderPermissionModeV1 | undefined;
		/** For a move that answers no stop and must start no turn. */
		readonly atRest?: boolean;
	},
): {
	readonly provider: Provider | undefined;
	readonly choiceOf: AgentAccountChoices["choiceOf"];
	readonly pool: readonly AccountChoice[];
	/** For an entry that stays shown while the move can't be made (`atRest`):
	 * where it would go, every login there, and what keeps it. */
	readonly shown?: {
		readonly provider: Provider;
		readonly logins: readonly AccountChoice[];
		readonly held?: "plan" | "outdated";
		/** Whether a recovery group keeps the agent off that login. */
		outsideGroup(id: string): boolean;
	};
} {
	const terminal = agent.runtimeBinding?.runtime === "hmux_managed_v1";
	const profileId = agentManagerBackendProfileId(agent);
	const target = permissionMode && providerMoveTarget(agent.provider, permissionMode, terminal);
	// An older backend moves fewer agents, such as Chats to Codex alone, and
	// says which.
	const asks = target !== undefined && asksBackendForMove(target, terminal, atRest);
	const [answered, setAnswered] = useState<{ profileId: string; target: Provider; terminal: boolean; moves: boolean | undefined }>();
	useEffect(() => {
		if (!asks || profileId === undefined) return;
		let shown = true;
		void backendMovesAgent(profileId, target, terminal, atRest).then((moves) => {
			if (shown) setAnswered({ profileId, target, terminal, moves });
		});
		return () => {
			shown = false;
		};
	}, [asks, profileId, target, terminal, atRest]);
	const answer =
		answered?.profileId === profileId && answered?.target === target && answered?.terminal === terminal
			? answered?.moves
			: undefined;
	const moves = !asks || answer === true;
	const ownRead = !own.backend?.loading && !own.backend?.failed;
	const provider = moves && ownRead ? target : undefined;
	const held = !atRest ? undefined : permissionMode === "plan" ? "plan" : asks && answer === false ? "outdated" : undefined;
	const heldFrom = held && ownRead ? providerMoveTarget(agent.provider, "default", terminal) : undefined;
	const listed = provider ?? heldFrom;
	const { choices, choiceOf, inRecoveryGroup } = useAgentAccountChoices(agent, { accounts, project, provider: listed }, false);
	const ownGrouped = own.inRecoveryGroup(currentCredentialId);
	return {
		provider,
		choiceOf,
		pool:
			provider && !ownGrouped
				? choices.filter((account) => !inRecoveryGroup(account.id))
				: [],
		...(atRest && listed && {
			shown: {
				provider: listed,
				logins: choices,
				...(held && { held }),
				outsideGroup: (id: string) => ownGrouped || inRecoveryGroup(id),
			},
		}),
	};
}

/** The provider an agent can go on with and its logins, and the move there. */
export interface ProviderMoveTo {
	readonly provider: Provider;
	readonly pool: readonly AccountChoice[];
	readonly perform: (credentialId: string) => Promise<AgentCredentialTransitionResult>;
}

/** Answers the latest failure of `agentId` once, by `perform`, which takes the
 * agent to `target`: the episode records how, so no other move answers it
 * again, and where, so that the agent's arrival there answers it when
 * `perform`'s own answer can't (#2662). */
export async function answerFailureOnce(
	agentId: string,
	failure: LatestTurnFailure | undefined,
	perform: () => Promise<AgentCredentialTransitionResult>,
	target: HandoffTarget,
): Promise<void> {
	if (!failure) throw new Error("handoff_undecided");
	const attempt = usageLimitHandoffState.begin(agentId, failure.createdAtMs, target);
	if (!attempt) throw new Error("handoff_already_performed");
	await usageLimitHandoffState.settleBy(attempt, perform);
}

/** The person's press on a move, kept for the failure it answered: while it
 * moves, and why it didn't once it failed. */
interface ProviderMovePress {
	readonly offer: ProviderMoveOffer;
	readonly failureAtMs: number;
	readonly error?: string;
	/** Refused in a way another press can't change, such as the
	 * organization rule: the offer doesn't come back for this failure. */
	readonly final?: boolean;
	/** Refused for that login's own folder: another login may take the
	 * agent. */
	readonly folderTaken?: boolean;
	/** The login is still at its limit. */
	readonly atLimit?: boolean;
	/** False while the move may still go ahead: under way, or not learnt
	 * in time (#2662). */
	readonly failed?: boolean;
}

/** The press that moves an agent to another provider after a stop at its
 * limit, for its Chat and its card in Work. */
export function useProviderMovePress({
	agentId,
	failure,
	move: chosen,
	moveTo,
	locked,
	handled,
	clear,
}: {
	readonly agentId: string;
	/** The failure the press answers. */
	readonly failure: LatestTurnFailure | undefined;
	/** What `useUsageLimitDecision` offers. */
	readonly move: ProviderMoveOffer | undefined;
	readonly moveTo: ProviderMoveTo | undefined;
	readonly locked: boolean;
	/** Something answered the failure already. */
	readonly handled: boolean;
	readonly clear: () => void;
}): {
	/** The move under way, or else the one on offer. */
	readonly moving: ProviderMoveOffer | undefined;
	readonly offer: ProviderMoveOffer | undefined;
	/** Why the last press didn't move the agent, and where to; the offer itself
	 * comes back when it still holds. */
	readonly failed: { readonly provider: Provider; readonly error: string; readonly failed: boolean } | undefined;
	readonly request: () => Promise<void>;
} {
	const [press, setPress] = useState<ProviderMovePress>();
	const moveToRef = useRef(moveTo);
	moveToRef.current = moveTo;
	const failureRef = useRef(failure);
	failureRef.current = failure;
	const pressed = press && press.failureAtMs === failure?.createdAtMs ? press : undefined;
	// A login that a press found still at its limit has no room to be chosen by
	// any more, yet the next press reads it again.
	const kept = pressed?.atLimit && pressed.offer.provider === moveTo?.provider ? pressed.offer : undefined;
	const move = chosen ?? kept;
	const request = useCallback(async () => {
		const other = moveToRef.current;
		const latest = failureRef.current;
		if (locked || !move || other?.provider !== move.provider || !latest) throw new Error("handoff_undecided");
		const failureAtMs = latest.createdAtMs;
		setPress({ offer: move, failureAtMs });
		try {
			await answerFailureOnce(agentId, latest, () => other.perform(move.targetCredentialId), {
				provider: move.provider,
				credentialId: move.targetCredentialId,
			});
			clear();
			setPress(undefined);
		} catch (error) {
			if (isProjectAccountsNotAllowed(error)) {
				setPress(undefined);
				throw error;
			}
			setPress({
				offer: move,
				failureAtMs,
				error: error instanceof Error ? error.message : String(error),
				failed: !isSwitchNotFailed(error) && !isMoveAsking(error) && !isMoveAtLimit(error),
				// A login still at its limit may have room at the next press. A
				// switch under way finishes by itself: nothing to press again.
				// One Dure couldn't learn of in time is offered again, since a
				// press reads the agent first and one that finds it there moves
				// nothing (#2662).
				final: !(switchMayWorkAgain(error) || isSwitchUnconfirmed(error) || isMoveAtLimit(error)),
				folderTaken: isOccupiedFolderFailure(error),
				atLimit: isMoveAtLimit(error),
			});
			throw error;
		}
	}, [agentId, clear, locked, move]);
	return {
		// The pressed offer stays on screen while it moves, under its own words.
		moving: pressed && pressed.error === undefined ? { ...pressed.offer, moving: true } : undefined,
		// Only a failure another press may get past (no answer, a busy backend,
		// a move Dure couldn't learn of) offers the move again.
		// After a taken folder, another login is the person's to choose, by name.
		offer:
			pressed?.final && !(pressed.folderTaken && move?.targetCredentialId !== pressed.offer.targetCredentialId)
				? undefined
				: move,
		// Its line goes once the failure is answered.
		failed:
			pressed?.error === undefined || handled
				? undefined
				: { provider: pressed.offer.provider, error: pressed.error, failed: pressed.failed === true },
		request,
	};
}
