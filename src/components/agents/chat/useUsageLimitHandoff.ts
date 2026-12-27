import { useCallback, useEffect, useRef, useState } from "react";
import {
	type ProviderMoveOffer,
	recoveryAnswers,
	useUsageLimitDecision,
} from "@/components/agents/chat/useUsageLimitDecision";
import type {
	RecoveryHold,
	RecoveryObservation,
} from "@/lib/agents/accountRecoveryContract";
import {
	isSwitchNotFailed,
	isSwitchUnconfirmed,
	switchMayWorkAgain,
} from "@/lib/agents/accountSwitchFailure";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import type { UsageLimitHandoffDecision } from "@/lib/agents/usageLimitHandoffPolicy";
import {
	type HandoffTarget,
	usageLimitHandoffState,
} from "@/lib/agents/usageLimitHandoffState";
import { t } from "@/lib/i18n";
import type { Provider } from "@/types";

/** Why recovery kept the conversation on its account, as the handoff's error
 * says it. */
const HELD_HANDOFF_TEXT: Readonly<Record<RecoveryHold, string>> = {
	pinned: "agents.recovery.heldPinned",
	unlisted: "agents.recovery.heldUnlisted",
	outside_group: "agents.recovery.heldOutsideGroup",
	other_organization: "agents.recovery.heldOtherOrganization",
};

export type UsageLimitHandoffView =
	| { readonly kind: "none" }
	/** This episode was already acted on (here or in a previous mount of the
	 * pane). `answered`: the failed turn goes on, so no action is left. */
	| { readonly kind: "handled"; readonly answered: boolean }
	| {
			readonly kind: "failed";
			readonly error: string;
			readonly decision?: UsageLimitHandoffDecision;
	  }
	| { readonly kind: "deciding" }
	| { readonly kind: "decided"; readonly decision: UsageLimitHandoffDecision }
	/** The backend continues the failed turn on the same account at `atMs`,
	 * after the limit resets; the person can still act first. */
	| {
			readonly kind: "continues";
			readonly atMs: number;
			readonly decision?: UsageLimitHandoffDecision;
	  };

/** The person's press on a move, kept for the failure it answered: while it
 * moves, and why it didn't once it failed. */
interface ProviderMovePress {
	readonly offer: ProviderMoveOffer;
	readonly failureAtMs: number;
	readonly error?: string;
	/** Refused in a way another press can't change, such as the
	 * organization rule: the offer doesn't come back for this failure. */
	readonly final?: boolean;
	/** False while the move may still go ahead: under way, or not learnt
	 * in time (#2662). */
	readonly failed?: boolean;
}

/** Manual account suggestions and the backend's observed automatic outcome.
 * Mounting a conversation never changes its account or sends retained input. */
export function useUsageLimitHandoff({
	agentId,
	provider,
	recovery,
	accountMovesLocked,
	currentCredentialId,
	model,
	pool,
	failure,
	performAccountSwitch,
	held,
	heldDetailText,
	moveTo,
}: {
	readonly agentId: string;
	readonly provider: Provider;
	readonly recovery?: RecoveryObservation | null;
	/** Why the backend's recovery keeps the conversation on its own account,
	 * and that account's name; a stop then says so instead of "no account". */
	readonly held?: {
		readonly reason: RecoveryHold;
		readonly account: string;
		readonly detail?: string;
	};
	/** Group boundary detail when recovery stopped without a `held` reason
	 * (for example, every mate in its group is signed out or full). */
	readonly heldDetailText?: string;
	/** The toolbar switcher's own disabled predicate; while true the pane
	 * neither offers nor performs an account move. */
	readonly accountMovesLocked: boolean;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model?: string | null;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	readonly performAccountSwitch: (
		credentialId: string,
	) => Promise<AgentCredentialTransitionResult>;
	/** The provider this agent can go on with and its logins, and the move
	 * there; none where it can't. */
	readonly moveTo?: {
		readonly provider: Provider;
		readonly pool: readonly AccountChoice[];
		readonly perform: (
			credentialId: string,
		) => Promise<AgentCredentialTransitionResult>;
	};
}): {
	readonly view: UsageLimitHandoffView;
	readonly requestHandoff: () => Promise<void>;
	/** Another provider's login to go on with, once no account of this one
	 * has room, `moving` while the press is out; none in any other case. */
	readonly providerMove: ProviderMoveOffer | undefined;
	/** Why the person's press on the latest failure didn't move the agent,
	 * and where to; the offer itself comes back when it still holds. */
	readonly providerMoveFailure:
		| {
				readonly provider: Provider;
				readonly error: string;
				readonly failed: boolean;
		  }
		| undefined;
	readonly requestProviderMove: () => Promise<void>;
} {
	const [press, setPress] = useState<ProviderMovePress>();
	const switchRef = useRef(performAccountSwitch);
	switchRef.current = performAccountSwitch;
	const moveToRef = useRef(moveTo);
	moveToRef.current = moveTo;
	const failureRef = useRef(failure);
	failureRef.current = failure;
	const { credentialFailure, episode, decision, move, clear } =
		useUsageLimitDecision({
			agentId,
			provider,
			currentCredentialId,
			model,
			pool,
			failure,
			moveTo,
		});
	const handled = episode !== undefined && episode.result.kind !== "failed";

	/** Answers the latest failure once, by `perform`, which takes the agent
	 * to `target`: the episode records how, so no other move answers it
	 * again, and where, so that the agent's arrival there answers it when
	 * `perform`'s own answer can't (#2662). */
	const answerOnce = useCallback(
		async (
			perform: () => Promise<AgentCredentialTransitionResult>,
			target: HandoffTarget,
		) => {
			const latest = failureRef.current;
			if (!latest) throw new Error("handoff_undecided");
			const attempt = usageLimitHandoffState.begin(
				agentId,
				latest.createdAtMs,
				target,
			);
			if (!attempt) {
				throw new Error("handoff_already_performed");
			}
			await usageLimitHandoffState.settleBy(attempt, perform);
			clear();
		},
		[agentId, clear],
	);

	const requestHandoff = useCallback(async () => {
		if (accountMovesLocked || !decision) throw new Error("handoff_undecided");
		if (decision.kind === "refused") {
			throw new Error(
				`handoff_refused:${decision.code}: ${decision.nextAction}`,
			);
		}
		await answerOnce(() => switchRef.current(decision.targetCredentialId), {
			provider,
			credentialId: decision.targetCredentialId,
		});
	}, [answerOnce, decision, accountMovesLocked, provider]);

	const requestProviderMove = useCallback(async () => {
		const other = moveToRef.current;
		const failureAtMs = failureRef.current?.createdAtMs;
		if (
			accountMovesLocked ||
			!move ||
			other?.provider !== move.provider ||
			failureAtMs === undefined
		)
			throw new Error("handoff_undecided");
		setPress({ offer: move, failureAtMs });
		try {
			await answerOnce(() => other.perform(move.targetCredentialId), {
				provider: move.provider,
				credentialId: move.targetCredentialId,
			});
			setPress(undefined);
		} catch (error) {
			setPress({
				offer: move,
				failureAtMs,
				error: error instanceof Error ? error.message : String(error),
				failed: !isSwitchNotFailed(error),
				// A switch under way finishes by itself: nothing to press again.
				// One Dure couldn't learn of in time is offered again, since a
				// press reads the agent first and one that finds it there moves
				// nothing (#2662).
				final: !(switchMayWorkAgain(error) || isSwitchUnconfirmed(error)),
			});
			throw error;
		}
	}, [answerOnce, move, accountMovesLocked]);
	// A move that ended in an error and got there after all, by itself or by
	// the person's hand, answers its failure then (#2662). Any surface of the
	// agent that sees it there says so, whichever pressed it, and also when
	// the agent got there before the error came back.
	const endedInError = episode?.result.kind === "failed";
	useEffect(() => {
		if (!endedInError || currentCredentialId === undefined) return;
		usageLimitHandoffState.arrived(agentId, {
			provider,
			credentialId: currentCredentialId,
		});
	}, [agentId, provider, currentCredentialId, endedInError]);
	const pressed =
		press && press.failureAtMs === credentialFailure?.createdAtMs
			? press
			: undefined;
	// Its line goes once the failure is answered.
	const providerMoveFailure =
		pressed?.error === undefined || handled
			? undefined
			: {
					provider: pressed.offer.provider,
					error: pressed.error,
					failed: pressed.failed === true,
				};
	// The pressed offer stays on screen while it moves, under its own words.
	const moving: ProviderMoveOffer | undefined =
		pressed && pressed.error === undefined
			? { ...pressed.offer, moving: true }
			: undefined;
	// Only a failure another press may get past (no answer, a busy backend,
	// a move Dure couldn't learn of) offers the move again.
	const offer = pressed?.final ? undefined : move;

	const view: UsageLimitHandoffView = !credentialFailure
		? { kind: "none" }
		: episode?.result.kind === "failed"
			? { kind: "failed", error: episode.result.error, decision }
			: handled
				? {
						kind: "handled",
						answered:
							episode.result.kind === "completed" && episode.result.continues,
					}
				: decision
					? { kind: "decided", decision }
					: { kind: "deciding" };
	if (!episode && recoveryAnswers(recovery)) {
		return {
			view: { kind: "handled", answered: true },
			requestHandoff,
			providerMove: undefined,
			providerMoveFailure: undefined,
			requestProviderMove,
		};
	}
	if (recovery && !episode && recovery.stopped?.kind !== "superseded") {
		if (
			recovery.resumeAtMs !== undefined &&
			!recovery.stopped &&
			recovery.turnState === null
		) {
			return {
				view: { kind: "continues", atMs: recovery.resumeAtMs, decision },
				requestHandoff,
				// The person may go on now rather than wait for the reset.
				providerMove: offer,
				providerMoveFailure,
				requestProviderMove,
			};
		}
		if (recovery.stopped || recovery.turnState === "failed") {
			const groupDetail = held?.detail ?? heldDetailText;
			const stopped =
				recovery.stopped?.kind === "exhausted" ||
				recovery.stopped?.kind === "failed";
			const error =
				stopped && held
					? groupDetail && held.reason === "outside_group"
						? groupDetail
						: groupDetail
							? `${t(HELD_HANDOFF_TEXT[held.reason], { account: held.account })} ${groupDetail}`
							: t(HELD_HANDOFF_TEXT[held.reason], { account: held.account })
					: stopped && groupDetail
						? `${groupDetail} ${t("agents.recovery.chooseAccountToContinue")}`
						: t(
								recovery.stopped?.kind === "exhausted"
									? "agents.recovery.exhausted"
									: "agents.recovery.failed",
							);
			return {
				view: {
					kind: "failed",
					decision,
					error,
				},
				requestHandoff,
				providerMove: offer,
				providerMoveFailure,
				requestProviderMove,
			};
		}
	}
	return {
		view,
		requestHandoff,
		providerMove: moving ?? (handled ? undefined : offer),
		providerMoveFailure,
		requestProviderMove,
	};
}
