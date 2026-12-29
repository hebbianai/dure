import { useCallback, useEffect, useRef, useState } from "react";
import {
	type AgentAccountChoices,
	useAgentAccountChoices,
} from "@/components/agents/useAgentAccountChoices";
import type { ProviderMoveOffer } from "@/components/agents/chat/useUsageLimitDecision";
import { isMoveAsking, isOccupiedFolderFailure, isSwitchNotFailed, isSwitchUnconfirmed, switchMayWorkAgain } from "@/lib/agents/accountSwitchFailure";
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
 * inside its group (#4643). One whose folder is known to hold its own files
 * where Dure shares the provider's can't take the agent. */
export function useProviderMoveLogins(
	agent: Agent,
	{
		accounts,
		project,
		own,
		currentCredentialId,
		permissionMode,
	}: {
		readonly accounts: AccountProfile[];
		readonly project: Project | undefined;
		readonly own: Pick<AgentAccountChoices, "backend" | "inRecoveryGroup">;
		readonly currentCredentialId: string | undefined;
		/** The agent's mode, none while it isn't read. */
		readonly permissionMode: DureProviderPermissionModeV1 | undefined;
	},
): {
	readonly provider: Provider | undefined;
	readonly choiceOf: AgentAccountChoices["choiceOf"];
	readonly pool: readonly AccountChoice[];
	readonly skip: (credentialId: string) => void;
} {
	const [skipped, setSkipped] = useState<{ readonly agentId: string; readonly ids: readonly string[] }>();
	const skip = useCallback(
		(id: string) =>
			setSkipped((before) => ({
				agentId: agent.id,
				ids: [...(before?.agentId === agent.id ? before.ids : []), id],
			})),
		[agent.id],
	);
	const skippedIds = skipped?.agentId === agent.id ? skipped.ids : [];
	const terminal = agent.runtimeBinding?.runtime === "hmux_managed_v1";
	const profileId = agentManagerBackendProfileId(agent);
	const target = permissionMode && providerMoveTarget(agent.provider, permissionMode, terminal);
	// An older backend moves fewer agents, such as Chats to Codex alone, and
	// says which.
	const asks = target !== undefined && asksBackendForMove(target, terminal);
	const [answered, setAnswered] = useState<{ profileId: string; target: Provider; terminal: boolean; moves: boolean }>();
	useEffect(() => {
		if (!asks || profileId === undefined) return;
		let shown = true;
		void backendMovesAgent(profileId, target, terminal).then((moves) => {
			if (shown) setAnswered({ profileId, target, terminal, moves });
		});
		return () => {
			shown = false;
		};
	}, [asks, profileId, target, terminal]);
	const moves =
		!asks ||
		(answered?.moves === true &&
			answered.profileId === profileId &&
			answered.target === target &&
			answered.terminal === terminal);
	const provider =
		moves &&
		!own.backend?.loading &&
		!own.backend?.failed
			? target
			: undefined;
	const { choices, choiceOf, inRecoveryGroup } = useAgentAccountChoices(agent, { accounts, project, provider }, false);
	return {
		provider,
		choiceOf,
		pool:
			provider && !own.inRecoveryGroup(currentCredentialId)
				? choices.filter(
						(account) => !inRecoveryGroup(account.id) && !account.blocked && !skippedIds.includes(account.id),
					)
				: [],
		skip,
	};
}

/** The provider an agent can go on with and its logins, and the move there. */
export interface ProviderMoveTo {
	readonly provider: Provider;
	readonly pool: readonly AccountChoice[];
	readonly perform: (credentialId: string) => Promise<AgentCredentialTransitionResult>;
	/** Leaves a login out of `pool` that the backend said can't take the
	 * agent, so that the next one is offered. */
	readonly skip: (credentialId: string) => void;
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
	/** The login's folder can't take the agent: another login is offered by
	 * its name, or none. */
	readonly folderTaken?: boolean;
	/** False while the move may still go ahead: under way, or not learnt
	 * in time (#2662). */
	readonly failed?: boolean;
}

/** The press that moves an agent to another provider after a stop at its
 * limit, for its Chat and its card in Work. */
export function useProviderMovePress({
	agentId,
	failure,
	move,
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
			const folderTaken = isOccupiedFolderFailure(error);
			if (folderTaken) other.skip(move.targetCredentialId);
			setPress({
				folderTaken,
				offer: move,
				failureAtMs,
				error: error instanceof Error ? error.message : String(error),
				failed: !isSwitchNotFailed(error) && !isMoveAsking(error),
				// A switch under way finishes by itself: nothing to press again.
				// One Dure couldn't learn of in time is offered again, since a
				// press reads the agent first and one that finds it there moves
				// nothing (#2662).
				final: !(switchMayWorkAgain(error) || isSwitchUnconfirmed(error)),
			});
			throw error;
		}
	}, [agentId, clear, locked, move]);
	const pressed = press && press.failureAtMs === failure?.createdAtMs ? press : undefined;
	return {
		// The pressed offer stays on screen while it moves, under its own words.
		moving: pressed && pressed.error === undefined ? { ...pressed.offer, moving: true } : undefined,
		// Only a failure another press may get past (no answer, a busy backend,
		// a move Dure couldn't learn of) offers the move again.
		// Another login than the refused one is the person's to choose, by name.
		offer: pressed?.folderTaken
			? move && move.targetCredentialId !== pressed.offer.targetCredentialId
				? { ...move, named: true }
				: undefined
			: pressed?.final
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
